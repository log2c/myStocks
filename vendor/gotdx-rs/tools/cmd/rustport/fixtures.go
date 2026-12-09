package main

import (
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"time"

	"github.com/bensema/gotdx"
	"github.com/bensema/gotdx/proto"
)

type fixtureSpec struct {
	Name        string
	Params      map[string]any
	Build       func() proto.RequestBuilder
	Parse       func(*proto.RespHeader, []byte) (any, error)
	Hosts       []string
	NoHandshake bool
	Handshake   func() proto.RequestBuilder
}

type fixtureMeta struct {
	Name      string `json:"name"`
	Method    string `json:"method"`
	Host      string `json:"host"`
	Source    string `json:"source"`
	GitCommit string `json:"git_commit"`
	Generated string `json:"generated_at"`
}

func runFixtures(outDir string, online bool, only string) error {
	if !online {
		return errors.New("offline synthetic fixtures are not implemented yet; run with --online")
	}
	specs := fixtureSpecs()
	if only != "" {
		filtered := specs[:0]
		for _, spec := range specs {
			if spec.Name == only {
				filtered = append(filtered, spec)
			}
		}
		specs = filtered
		if len(specs) == 0 {
			return fmt.Errorf("unknown protocol %q", only)
		}
	}
	hosts := gotdx.MainHostAddresses()
	if len(hosts) == 0 {
		return errors.New("no built-in hosts")
	}
	if len(hosts) > 5 {
		hosts = hosts[:5]
	}
	root, err := moduleRoot()
	if err != nil {
		return err
	}
	commit := gitCommit(root)
	if err := os.MkdirAll(outDir, 0o755); err != nil {
		return err
	}
	success := 0
	for index, spec := range specs {
		fmt.Printf("[%d/%d] %s ...\n", index+1, len(specs), spec.Name)
		if err := captureOne(outDir, spec, hosts, commit); err != nil {
			fmt.Fprintf(os.Stderr, "%s: %v\n", spec.Name, err)
			continue
		}
		success++
	}
	fmt.Printf("captured %d/%d fixtures into %s\n", success, len(specs), outDir)
	if success == 0 {
		return errors.New("no fixtures captured")
	}
	return nil
}

func captureOne(outDir string, spec fixtureSpec, hosts []string, commit string) error {
	if len(spec.Hosts) > 0 {
		hosts = spec.Hosts
	}
	var lastErr error
	for _, host := range hosts {
		frame, request, reply, err := capture(host, spec)
		if err != nil {
			lastErr = err
			continue
		}
		dir := filepath.Join(outDir, spec.Name)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return err
		}
		params, err := json.MarshalIndent(spec.Params, "", "  ")
		if err != nil {
			return err
		}
		expected, err := json.MarshalIndent(canonical(reply), "", "  ")
		if err != nil {
			return err
		}
		method := binary.LittleEndian.Uint16(request[10:12])
		meta, err := json.MarshalIndent(fixtureMeta{
			Name: spec.Name, Method: fmt.Sprintf("0x%04x", method), Host: host,
			Source: "live", GitCommit: commit, Generated: time.Now().UTC().Format(time.RFC3339),
		}, "", "  ")
		if err != nil {
			return err
		}
		files := map[string][]byte{
			"params.json":   append(params, '\n'),
			"request.hex":   []byte(hex.EncodeToString(request) + "\n"),
			"frame.hex":     []byte(hex.EncodeToString(frame) + "\n"),
			"expected.json": append(expected, '\n'),
			"meta.json":     append(meta, '\n'),
		}
		for name, data := range files {
			if err := os.WriteFile(filepath.Join(dir, name), data, 0o644); err != nil {
				return err
			}
		}
		fmt.Printf("%-32s method=0x%04x host=%s\n", spec.Name, method, host)
		return nil
	}
	if lastErr == nil {
		lastErr = errors.New("all hosts failed")
	}
	return lastErr
}

func capture(host string, spec fixtureSpec) ([]byte, []byte, any, error) {
	conn, err := net.DialTimeout("tcp", host, 2*time.Second)
	if err != nil {
		return nil, nil, nil, err
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(3 * time.Second))

	if !spec.NoHandshake {
		var handshake proto.RequestBuilder = proto.NewHello1()
		if spec.Handshake != nil {
			handshake = spec.Handshake()
		}
		handshakeBytes, err := handshake.BuildRequest()
		if err != nil {
			return nil, nil, nil, err
		}
		if _, err := conn.Write(handshakeBytes); err != nil {
			return nil, nil, nil, err
		}
		handshakeHeader := make([]byte, proto.MessageHeaderBytes)
		if _, err := io.ReadFull(conn, handshakeHeader); err != nil {
			return nil, nil, nil, fmt.Errorf("handshake header: %w", err)
		}
		var hs proto.RespHeader
		if err := binary.Read(bytes.NewReader(handshakeHeader), binary.LittleEndian, &hs); err != nil {
			return nil, nil, nil, err
		}
		hsPayload := make([]byte, hs.ZipSize)
		if _, err := io.ReadFull(conn, hsPayload); err != nil {
			return nil, nil, nil, fmt.Errorf("handshake payload: %w", err)
		}
	}

	obj := spec.Build()
	request, err := obj.BuildRequest()
	if err != nil {
		return nil, nil, nil, err
	}
	fmt.Fprintf(os.Stderr, "write %d bytes to %s\n", len(request), host)
	if _, err := conn.Write(request); err != nil {
		return nil, nil, nil, err
	}
	headerBytes := make([]byte, proto.MessageHeaderBytes)
	fmt.Fprintln(os.Stderr, "read header...")
	if _, err := io.ReadFull(conn, headerBytes); err != nil {
		return nil, nil, nil, err
	}
	var header proto.RespHeader
	if err := binary.Read(bytes.NewReader(headerBytes), binary.LittleEndian, &header); err != nil {
		return nil, nil, nil, err
	}
	if header.ZipSize > proto.MessageMaxBytes {
		return nil, nil, nil, fmt.Errorf("payload too large: %d", header.ZipSize)
	}
	raw := make([]byte, header.ZipSize)
	if _, err := io.ReadFull(conn, raw); err != nil {
		return nil, nil, nil, err
	}
	payload := raw
	if header.ZipSize != header.UnZipSize {
		reader, err := zlib.NewReader(bytes.NewReader(raw))
		if err != nil {
			return nil, nil, nil, err
		}
		limit := int64(proto.MessageMaxBytes*8) + 1
		payload, err = io.ReadAll(io.LimitReader(reader, limit))
		reader.Close()
		if err != nil {
			return nil, nil, nil, err
		}
		if len(payload) > proto.MessageMaxBytes*8 {
			return nil, nil, nil, errors.New("unzip limit exceeded")
		}
	}
	reply, err := spec.Parse(&header, payload)
	if err != nil {
		return nil, nil, nil, err
	}
	frame := append(append([]byte(nil), headerBytes...), raw...)
	// Normalize the request sequence id so byte comparisons are deterministic.
	normalized := append([]byte(nil), request...)
	if len(normalized) >= 5 {
		for i := 1; i <= 4; i++ {
			normalized[i] = 0
		}
	}
	return frame, normalized, reply, nil
}

func fixtureSpecs() []fixtureSpec {
	code := func(s string) [6]byte {
		var out [6]byte
		copy(out[:], s)
		return out
	}
	return []fixtureSpec{
		{
			Name: "hello1", Params: map[string]any{},
			Build: func() proto.RequestBuilder { return proto.NewHello1() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewHello1()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_count", Params: map[string]any{"market": 0, "date": 20261209},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityCount(&proto.GetSecurityCountRequest{Market: 0, Date: 20261209})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityCount(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_list", Params: map[string]any{"market": 0, "start": 0, "count": 10},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityList(&proto.GetSecurityListRequest{Market: 0, Start: 0, Count: 10})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityList(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_security_quotes",
			Params: map[string]any{"markets": []int{0, 1}, "codes": []string{"000001", "600519"}},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityQuotes(&proto.GetSecurityQuotesRequest{StockList: []proto.Stock{
					{Market: 0, Code: "000001"}, {Market: 1, Code: "600519"},
				}})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityQuotes(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_quotes_list",
			Params: map[string]any{
				"category": 6, "start": 0, "count": 10, "sort_type": 0, "reverse": false, "filter": 0,
			},
			Build: func() proto.RequestBuilder {
				return proto.NewGetQuotesList(&proto.GetQuotesListRequest{
					Category: 6, Start: 0, Count: 10, SortType: 0, SortReverse: 0, Filter: 0,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetQuotesList(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_quotes",
			Params: map[string]any{"markets": []int{0, 1}, "codes": []string{"000001", "600519"}},
			Build: func() proto.RequestBuilder {
				return proto.NewGetQuotes(&proto.GetQuotesRequest{Stocks: []proto.Stock{
					{Market: 0, Code: "000001"}, {Market: 1, Code: "600519"},
				}})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetQuotes(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_bars",
			Params: map[string]any{
				"market": 0, "code": "000001", "category": 4, "times": 1, "start": 0, "count": 10, "adjust": 0,
			},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityBars(&proto.GetSecurityBarsRequest{
					Market: 0, Code: code("000001"), Category: 4, Times: 1, Start: 0, Count: 10, Adjust: 0,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityBars(&proto.GetSecurityBarsRequest{Category: 4})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_index_bars",
			Params: map[string]any{
				"market": 1, "code": "000001", "category": 4, "times": 1, "start": 0, "count": 10, "adjust": 0,
			},
			Build: func() proto.RequestBuilder {
				return proto.NewGetIndexBars(&proto.GetIndexBarsRequest{
					Market: 1, Code: code("000001"), Category: 4, Times: 1, Start: 0, Count: 10, Adjust: 0,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetIndexBars(&proto.GetIndexBarsRequest{Category: 4})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_minute_time_data",
			Params: map[string]any{"market": 0, "code": "000001", "start": 0, "count": 100},
			Build: func() proto.RequestBuilder {
				return proto.NewGetMinuteTimeData(&proto.GetMinuteTimeDataRequest{
					Market: 0, Code: code("000001"), Start: 0, Count: 100,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetMinuteTimeData(&proto.GetMinuteTimeDataRequest{Code: code("000001")})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_history_minute_time_data",
			Params: map[string]any{"date": 20261208, "market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetHistoryMinuteTimeData(&proto.GetHistoryMinuteTimeDataRequest{
					Date: 20261208, Market: 0, Code: code("000001"),
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetHistoryMinuteTimeData(&proto.GetHistoryMinuteTimeDataRequest{Code: code("000001")})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_transaction_data",
			Params: map[string]any{"market": 0, "code": "000001", "start": 0, "count": 20},
			Build: func() proto.RequestBuilder {
				return proto.NewGetTransactionData(&proto.GetTransactionDataRequest{
					Market: 0, Code: code("000001"), Start: 0, Count: 20,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetTransactionData(&proto.GetTransactionDataRequest{Code: code("000001")})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_history_transaction_data",
			Params: map[string]any{"date": 20261208, "market": 0, "code": "000001", "start": 0, "count": 20},
			Build: func() proto.RequestBuilder {
				return proto.NewGetHistoryTransactionData(&proto.GetHistoryTransactionDataRequest{
					Date: 20261208, Market: 0, Code: code("000001"), Start: 0, Count: 20,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetHistoryTransactionData(&proto.GetHistoryTransactionDataRequest{
					Date: 20261208, Code: code("000001"),
				})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_index_info", Params: map[string]any{"market": 1, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetIndexInfo(&proto.GetIndexInfoRequest{Market: 1, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetIndexInfo(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_index_momentum", Params: map[string]any{"market": 1, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetIndexMomentum(&proto.GetIndexMomentumRequest{Market: 1, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetIndexMomentum(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_volume_profile", Params: map[string]any{"market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetVolumeProfile(&proto.GetVolumeProfileRequest{Market: 0, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetVolumeProfile(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_finance_info", Params: map[string]any{"market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetFinanceInfo(&proto.GetFinanceInfoRequest{Market: 0, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetFinanceInfo(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},

		{
			Name:   "get_quotes_encrypt",
			Params: map[string]any{"markets": []int{0, 1}, "codes": []string{"000001", "600519"}},
			Build: func() proto.RequestBuilder {
				return proto.NewGetQuotesEncrypt(&proto.GetQuotesEncryptRequest{Stocks: []proto.Stock{
					{Market: 0, Code: "000001"}, {Market: 1, Code: "600519"},
				}})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetQuotesEncrypt(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_list_old", Params: map[string]any{"market": 0, "start": 0},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityListOld(&proto.GetSecurityListOldRequest{Market: 0, Start: 0})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityListOld(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_auction",
			Params: map[string]any{"market": 0, "code": "000001", "start": 0, "count": 10},
			Build: func() proto.RequestBuilder {
				return proto.NewGetAuction(&proto.GetAuctionRequest{
					Market: 0, Code: code("000001"), Start: 0, Count: 10,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetAuction(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_top_board", Params: map[string]any{"category": 6, "size": 20},
			Build: func() proto.RequestBuilder {
				return proto.NewGetTopBoard(&proto.GetTopBoardRequest{Category: 6, Size: 20})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetTopBoard(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_unusual", Params: map[string]any{"market": 0, "start": 0, "count": 10},
			Build: func() proto.RequestBuilder {
				return proto.NewGetUnusual(&proto.GetUnusualRequest{Market: 0, Start: 0, Count: 10})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetUnusual(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_chart_sampling", Params: map[string]any{"market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetChartSampling(&proto.GetChartSamplingRequest{Market: 0, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetChartSampling(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_history_orders", Params: map[string]any{"date": 20261208, "market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetHistoryOrders(&proto.GetHistoryOrdersRequest{
					Date: 20261208, Market: 0, Code: code("000001"),
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetHistoryOrders(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},

		{
			Name: "get_company_category", Params: map[string]any{"market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetCompanyCategory(&proto.GetCompanyCategoryRequest{
					Market: 0, Code: code("000001"),
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetCompanyCategory(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_xdxr_info", Params: map[string]any{"market": 0, "code": "000001"},
			Build: func() proto.RequestBuilder {
				return proto.NewGetXDXRInfo(&proto.GetXDXRInfoRequest{Market: 0, Code: code("000001")})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetXDXRInfo(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},

		{
			Name: "get_company_content",
			Params: map[string]any{
				"market": 0, "code": "000001", "filename": "000001.txt", "start": 0, "length": 256,
			},
			Build: func() proto.RequestBuilder {
				var filename [80]byte
				copy(filename[:], "000001.txt")
				return proto.NewGetCompanyContent(&proto.GetCompanyContentRequest{
					Market: 0, Code: code("000001"), Filename: filename, Start: 0, Length: 256,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetCompanyContent(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},

		{
			Name: "get_file_meta", Params: map[string]any{"filename": "block.dat"},
			Build: func() proto.RequestBuilder {
				var filename [40]byte
				copy(filename[:], "block.dat")
				return proto.NewGetFileMeta(&proto.GetFileMetaRequest{Filename: filename})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetFileMeta(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "download_file", Params: map[string]any{"filename": "block.dat", "start": 0, "size": 100},
			Build: func() proto.RequestBuilder {
				var filename [300]byte
				copy(filename[:], "block.dat")
				return proto.NewDownloadFile(&proto.DownloadFileRequest{Start: 0, Size: 100, Filename: filename})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewDownloadFile(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_server_heartbeat", Params: map[string]any{},
			Build: func() proto.RequestBuilder { return proto.NewHeartBeat() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewHeartBeat()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_exchange_announcement", Params: map[string]any{},
			Build: func() proto.RequestBuilder { return proto.NewExchangeAnnouncement() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExchangeAnnouncement()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_announcement", Params: map[string]any{},
			Build: func() proto.RequestBuilder { return proto.NewAnnouncement() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewAnnouncement()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_server_info", Params: map[string]any{},
			Build: func() proto.RequestBuilder { return proto.NewInfo() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewInfo()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_feature452", Params: map[string]any{"start": 0, "count": 10},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityFeature452(&proto.GetSecurityFeature452Request{Start: 0, Count: 10})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityFeature452(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "get_security_bars_offset",
			Params: map[string]any{
				"market": 0, "code": "000001", "category": 4, "times": 1, "start": 0, "count": 10, "adjust": 0,
			},
			Build: func() proto.RequestBuilder {
				return proto.NewGetSecurityBarsOffset(&proto.GetSecurityBarsRequest{
					Market: 0, Code: code("000001"), Category: 4, Times: 1, Start: 0, Count: 10, Adjust: 0,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetSecurityBars(&proto.GetSecurityBarsRequest{Category: 4})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name:   "get_history_transaction_data_with_trans",
			Params: map[string]any{"date": 20261208, "market": 0, "code": "000001", "start": 0, "count": 20},
			Build: func() proto.RequestBuilder {
				return proto.NewGetHistoryTransactionDataWithTrans(&proto.GetHistoryTransactionDataRequest{
					Date: 20261208, Market: 0, Code: code("000001"), Start: 0, Count: 20,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewGetHistoryTransactionDataWithTrans(&proto.GetHistoryTransactionDataRequest{
					Date: 20261208, Code: code("000001"),
				})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},

		{
			Name: "ex_login", Params: map[string]any{},
			Hosts: gotdx.ExHostAddresses(), NoHandshake: true,
			Build: func() proto.RequestBuilder { return proto.NewExLogin() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExLogin()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "ex_count", Params: map[string]any{},
			Hosts:     gotdx.ExHostAddresses(),
			Handshake: func() proto.RequestBuilder { return proto.NewExLogin() },
			Build:     func() proto.RequestBuilder { return proto.NewExGetCount() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExGetCount()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "ex_category_list", Params: map[string]any{},
			Hosts:     gotdx.ExHostAddresses(),
			Handshake: func() proto.RequestBuilder { return proto.NewExLogin() },
			Build:     func() proto.RequestBuilder { return proto.NewExGetCategoryList() },
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExGetCategoryList()
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "ex_list", Params: map[string]any{"start": 0, "count": 10},
			Hosts:     gotdx.ExHostAddresses(),
			Handshake: func() proto.RequestBuilder { return proto.NewExLogin() },
			Build: func() proto.RequestBuilder {
				return proto.NewExGetList(&proto.ExGetListRequest{Start: 0, Count: 10})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExGetList(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "ex_quotes", Params: map[string]any{"categories": []int{74}, "codes": []string{"TSLA"}},
			Hosts:     gotdx.ExHostAddresses(),
			Handshake: func() proto.RequestBuilder { return proto.NewExLogin() },
			Build: func() proto.RequestBuilder {
				return proto.NewExGetQuotes(&proto.ExGetQuotesRequest{Stocks: []proto.ExStock{
					{Category: 74, Code: "TSLA"},
				}})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewExGetQuotes(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "ex_kline", Params: map[string]any{
				"category": 74, "code": "TSLA", "period": 4, "start": 0, "count": 5, "times": 1,
			},
			Hosts:     gotdx.ExHostAddresses(),
			Handshake: func() proto.RequestBuilder { return proto.NewExLogin() },
			Build: func() proto.RequestBuilder {
				var code [9]byte
				copy(code[:], "TSLA")
				return proto.NewExGetKLine(&proto.ExGetKLineRequest{
					Category: 74, Code: code, Period: 4, Times: 1, Start: 0, Count: 5,
				})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				var code [9]byte
				copy(code[:], "TSLA")
				o := proto.NewExGetKLine(&proto.ExGetKLineRequest{
					Category: 74, Code: code, Period: 4, Times: 1, Start: 0, Count: 5,
				})
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "mac_board_count", Params: map[string]any{"board_type": 255},
			Hosts: gotdx.MACHostAddresses(), NoHandshake: true,
			Build: func() proto.RequestBuilder {
				return proto.NewMACBoardCount(&proto.MACBoardListRequest{BoardType: 255})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewMACBoardCount(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "mac_quotes", Params: map[string]any{"market": 0, "code": "000001"},
			Hosts: gotdx.MACHostAddresses(), NoHandshake: true,
			Build: func() proto.RequestBuilder {
				var code [22]byte
				copy(code[:], "000001")
				return proto.NewMACQuotes(&proto.MACQuotesRequest{Market: 0, Code: code})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewMACQuotes(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
		{
			Name: "mac_transactions", Params: map[string]any{"market": 0, "code": "000001", "start": 0, "count": 10},
			Hosts: gotdx.MACHostAddresses(), NoHandshake: true,
			Build: func() proto.RequestBuilder {
				var code [22]byte
				copy(code[:], "000001")
				return proto.NewMACTransactions(&proto.MACTransactionsRequest{Market: 0, Code: code, Count: 10})
			},
			Parse: func(h *proto.RespHeader, p []byte) (any, error) {
				o := proto.NewMACTransactions(nil)
				if err := o.ParseResponse(h, p); err != nil {
					return nil, err
				}
				return o.Response(), nil
			},
		},
	}
}
