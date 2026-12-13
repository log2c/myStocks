//! NSError、block 回调裸指针仅在本模块解引用。
use super::{Notification, NotificationTicket};
use crate::{Error, Result};
use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationRequest, UNNotificationSettings, UNUserNotificationCenter,
};
use std::{
    path::Path,
    ptr::NonNull,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

pub(super) fn open_url(url: &str) -> Result<()> {
    let url = NSURL::URLWithString(&NSString::from_str(url))
        .ok_or_else(|| Error::invalid("URL", "Foundation rejected URL"))?;
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        return Err(Error::native("open URL", "NSWorkspace rejected URL"));
    }
    Ok(())
}
pub(super) fn open_path(path: &Path) -> Result<()> {
    let path_text = path
        .to_str()
        .ok_or_else(|| Error::invalid("path", "path is not valid UTF-8 for Foundation"))?;
    let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path_text), path.is_dir());
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        return Err(Error::native("open path", "NSWorkspace rejected path"));
    }
    Ok(())
}

pub(super) fn open_background(target: &std::ffi::OsStr) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if target.as_bytes().contains(&0) {
        return Err(Error::invalid("system opener", "NUL is not allowed"));
    }
    let output = std::process::Command::new("/usr/bin/open")
        .arg("--")
        .arg(target)
        .output()
        .map_err(|e| Error::io("start system opener", e))?;
    if !output.status.success() {
        return Err(Error::native(
            "system opener",
            format!(
                "{}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    Ok(())
}

fn center() -> Result<objc2::rc::Retained<UNUserNotificationCenter>> {
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return Err(Error::unsupported(
            "macOS notifications require an application bundle with CFBundleIdentifier",
        ));
    }
    Ok(UNUserNotificationCenter::currentNotificationCenter())
}

pub(super) fn request_permission() -> Result<NotificationTicket> {
    let center = center()?;
    let (sender, receiver) = mpsc::channel();
    let block = RcBlock::new(move |granted: objc2::runtime::Bool, error: *mut NSError| {
        let result = if let Some(error) = error_text(error) {
            Err(Error::native("request notification permission", error))
        } else if !granted.as_bool() {
            Err(Error::native(
                "request notification permission",
                "authorization denied",
            ))
        } else {
            Ok(())
        };
        if let Err(error) = sender.send(result) {
            tracing::error!(%error, "notification permission receiver dropped");
        }
    });
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &block);
    Ok(NotificationTicket::from_receiver(receiver))
}

pub(super) fn notify(notification: &Notification) -> Result<NotificationTicket> {
    let center = center()?;
    let (sender, receiver) = mpsc::channel();
    let title = notification.title.clone();
    let body = notification.body.clone();
    let settings_block = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: Apple 的 completionHandler 保证 settings 在回调期间非空且有效；不保存引用。
        let authorization = unsafe { settings.as_ref() }.authorizationStatus();
        if authorization != UNAuthorizationStatus::Authorized
            && authorization != UNAuthorizationStatus::Provisional
        {
            let result = Err(Error::native(
                "submit system notification",
                if authorization == UNAuthorizationStatus::NotDetermined {
                    "notification permission has not been requested"
                } else {
                    "notification permission is denied"
                },
            ));
            if let Err(error) = sender.send(result) {
                tracing::error!(%error, "notification result receiver dropped");
            }
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = format!(
            "mystocks.{}.{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        );
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        let completion_sender = sender.clone();
        let completion = RcBlock::new(move |error: *mut NSError| {
            let result = error_text(error).map_or(Ok(()), |error| {
                Err(Error::native("submit system notification", error))
            });
            if let Err(error) = completion_sender.send(result) {
                tracing::error!(%error, "notification result receiver dropped");
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&completion));
    });
    center.getNotificationSettingsWithCompletionHandler(&settings_block);
    Ok(NotificationTicket::from_receiver(receiver))
}

fn error_text(error: *mut NSError) -> Option<String> {
    // SAFETY: NSError* 来自 Apple 的回调，允许为空；非空时只在该回调期间读取并复制描述字符串。
    unsafe { error.as_ref() }.map(|error| error.localizedDescription().to_string())
}
