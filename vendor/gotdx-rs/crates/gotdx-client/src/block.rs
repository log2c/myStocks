//! TDX block-file parsing (`block.dat` and friends).

use gotdx_proto::codec::gbk_to_utf8;

use crate::error::{Error, Result};

/// One flattened block member entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockFlatItem {
    pub block_name: String,
    pub block_type: u16,
    pub code_index: usize,
    pub code: String,
}

/// One block group with member codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockGroup {
    pub block_name: String,
    pub block_type: u16,
    pub stock_count: usize,
    pub codes: Vec<String>,
}

fn block_count(data: &[u8]) -> Result<(usize, usize)> {
    if data.len() < 386 {
        return Err(Error::InvalidInput(format!(
            "invalid block data length: {}",
            data.len()
        )));
    }
    let total = usize::from(u16::from_le_bytes([data[384], data[385]]));
    Ok((total, 386))
}

/// Parses a block file into flattened member entries.
pub fn parse_block_flat(data: &[u8]) -> Result<Vec<BlockFlatItem>> {
    let (total, mut pos) = block_count(data)?;
    let mut result = Vec::with_capacity(total);
    for block_index in 0..total {
        if pos + 13 > data.len() {
            return Err(Error::InvalidInput(format!(
                "invalid block header {block_index}"
            )));
        }
        let block_name = gbk_to_utf8(&data[pos..pos + 9]);
        pos += 9;
        let stock_count = usize::from(u16::from_le_bytes([data[pos], data[pos + 1]]));
        let block_type = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        pos += 4;
        let block_stock_begin = pos;
        for code_index in 0..stock_count {
            if pos + 7 > data.len() {
                return Err(Error::InvalidInput(format!(
                    "invalid block code {block_index}:{code_index}"
                )));
            }
            result.push(BlockFlatItem {
                block_name: block_name.clone(),
                block_type,
                code_index,
                code: gbk_to_utf8(&data[pos..pos + 7]),
            });
            pos += 7;
        }
        pos = block_stock_begin + 2800;
    }
    Ok(result)
}

/// Parses a block file into block groups.
pub fn parse_block_groups(data: &[u8]) -> Result<Vec<BlockGroup>> {
    let (total, mut pos) = block_count(data)?;
    let mut result = Vec::with_capacity(total);
    for block_index in 0..total {
        if pos + 13 > data.len() {
            return Err(Error::InvalidInput(format!(
                "invalid block header {block_index}"
            )));
        }
        let block_name = gbk_to_utf8(&data[pos..pos + 9]);
        pos += 9;
        let stock_count = usize::from(u16::from_le_bytes([data[pos], data[pos + 1]]));
        let block_type = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        pos += 4;
        let block_stock_begin = pos;
        let mut codes = Vec::with_capacity(stock_count);
        for code_index in 0..stock_count {
            if pos + 7 > data.len() {
                return Err(Error::InvalidInput(format!(
                    "invalid block code {block_index}:{code_index}"
                )));
            }
            codes.push(gbk_to_utf8(&data[pos..pos + 7]));
            pos += 7;
        }
        result.push(BlockGroup {
            block_name,
            block_type,
            stock_count,
            codes,
        });
        pos = block_stock_begin + 2800;
    }
    Ok(result)
}

/// Parses pipe-delimited text tables (`|` separated, empty lines skipped).
pub fn parse_table(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        rows.push(line.split('|').map(str::to_string).collect());
    }
    rows
}

/// Minimal CSV parser handling quoted fields and doubled quotes.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                    }
                }
                other => field.push(other),
            }
            continue;
        }
        match ch {
            '"' => in_quotes = true,
            ',' => {
                row.push(std::mem::take(&mut field));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                if !(row.len() == 1 && row[0].is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            '\r' => {}
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_block() -> Vec<u8> {
        let mut data = vec![0u8; 384 + 2 + 13 + 2800];
        data[384] = 1;
        data[385] = 0;
        let pos = 386;
        data[pos..pos + 9].copy_from_slice(b"TEST\0\0\0\0\0");
        data[pos + 9..pos + 11].copy_from_slice(&1u16.to_le_bytes());
        data[pos + 11..pos + 13].copy_from_slice(&5u16.to_le_bytes());
        data[pos + 13..pos + 20].copy_from_slice(b"000001\0");
        data
    }

    #[test]
    fn parses_flat_and_grouped() {
        let data = synthetic_block();
        let flat = parse_block_flat(&data).unwrap();
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].block_name, "TEST");
        assert_eq!(flat[0].block_type, 5);
        assert_eq!(flat[0].code, "000001");
        let groups = parse_block_groups(&data).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].codes, vec!["000001"]);
    }

    #[test]
    fn parses_tables() {
        let rows = parse_table("a|b\n1|2\n\n");
        assert_eq!(rows, vec![vec!["a", "b"], vec!["1", "2"]]);
        let csv = parse_csv("a,b\n\"x,y\",2\n");
        assert_eq!(csv, vec![vec!["a", "b"], vec!["x,y", "2"]]);
    }
}
