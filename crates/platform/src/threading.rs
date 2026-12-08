//! 主线程凭据；创建、使用和销毁原生 UI 对象必须位于同一主线程。
#[cfg(target_os = "windows")]
use std::sync::OnceLock;
use std::{
    marker::PhantomData,
    rc::Rc,
    thread::{self, ThreadId},
};

use crate::{Error, Result};

/// 不可 Send/Sync 的主线程凭据。Windows 必须首先在真正的 UI 线程构造。
#[derive(Debug, Clone)]
pub struct MainThread {
    id: ThreadId,
    _not_send_sync: PhantomData<Rc<()>>,
}

impl MainThread {
    pub fn new() -> Result<Self> {
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            return Err(Error::WrongThread {
                operation: "create main-thread token",
            });
        }
        #[cfg(target_os = "windows")]
        {
            static UI_THREAD: OnceLock<ThreadId> = OnceLock::new();
            if *UI_THREAD.get_or_init(|| thread::current().id()) != thread::current().id() {
                return Err(Error::WrongThread {
                    operation: "create main-thread token",
                });
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        return Err(Error::unsupported("native desktop main thread"));

        #[cfg(any(target_os = "macos", target_os = "windows"))]
        Ok(Self {
            id: thread::current().id(),
            _not_send_sync: PhantomData,
        })
    }

    pub fn check(&self, operation: &'static str) -> Result<()> {
        if self.id != thread::current().id() {
            return Err(Error::WrongThread { operation });
        }
        #[cfg(target_os = "macos")]
        if objc2::MainThreadMarker::new().is_none() {
            return Err(Error::WrongThread { operation });
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn marker(&self) -> Result<objc2::MainThreadMarker> {
        self.check("AppKit operation")?;
        objc2::MainThreadMarker::new().ok_or(Error::WrongThread {
            operation: "AppKit operation",
        })
    }
}
