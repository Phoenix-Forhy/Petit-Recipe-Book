//! 进程内 WinRT OCR（Windows.Media.Ocr），不依赖 PowerShell 子进程。
//!
//! 背景：旧实现通过常驻/短命 PowerShell 子进程调用 WinRT OCR。在 tao/wry 的
//! windows 子系统 GUI 进程里，子进程会莫名退出（exit code 5）或 stdin 管道被
//! 关闭（os error 232），导致读菜名全部失败。改为进程内直接调用 WinRT 后，
//! 不再有任何子进程/IPC，从根本上消除这类问题。同一套 API 已在独立探针中
//! 验证可正确识别中文菜名。

use std::cell::Cell;
use std::path::Path;

use windows::Graphics::Imaging::BitmapDecoder;
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::vision::Line;

thread_local! {
    /// 每个线程独立记录自己是否已初始化 COM。WinRT/COM 是线程相关的，
    /// 必须在真正调用 WinRT 的那个线程上初始化（扫描跑在后台线程）。
    static COM_READY: Cell<bool> = const { Cell::new(false) };
}

/// 初始化当前线程的 COM（WinRT 调用前置条件）。每线程幂等。
fn ensure_com() {
    COM_READY.with(|ready| {
        if !ready.get() {
            unsafe {
                // S_FALSE(0x00000001) 表示该线程已初始化，同样视为成功。
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            ready.set(true);
        }
    });
}

pub struct Ocr {
    /// 累计识别调用次数（性能诊断用）
    pub calls: u32,
}

impl Ocr {
    /// 保持与原接口兼容：现在只是确保 COM 已初始化，不再启动任何进程。
    pub fn spawn() -> Result<Self, String> {
        Self::spawn_named("prb_ocr")
    }

    /// tag 参数保留仅为兼容旧调用点；进程内 OCR 不再需要独立脚本名。
    pub fn spawn_named(_tag: &str) -> Result<Self, String> {
        // 只初始化本线程 COM；真正的 WinRT 引擎在 recognize 所在线程创建，
        // 避免"在 A 线程探活、在 B 线程识别"的跨线程 COM 混用。
        ensure_com();
        Ok(Self { calls: 0 })
    }

    pub fn recognize(&mut self, image: &Path) -> Result<Vec<Line>, String> {
        self.calls += 1;
        recognize_in_process(image)
    }

    /// 与原短命进程接口兼容：现在同样走进程内 OCR。
    pub fn recognize_once(image: &Path) -> Result<Vec<Line>, String> {
        ensure_com();
        recognize_in_process(image)
    }
}

/// 进程内识别：图片字节 → 内存流 → BitmapDecoder → SoftwareBitmap → OcrEngine。
fn recognize_in_process(image: &Path) -> Result<Vec<Line>, String> {
    // 识别一定发生在调用线程，COM 必须在此线程初始化（扫描在后台线程跑）。
    ensure_com();
    let bytes = std::fs::read(image)
        .map_err(|e| format!("读取菜名裁剪图失败: {e}"))?;

    let lines = (|| -> windows::core::Result<Vec<Line>> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&bytes)?;
        writer.StoreAsync()?.get()?;
        writer.DetachStream()?;
        stream.Seek(0)?;

        let decoder = BitmapDecoder::CreateAsync(&stream)?.get()?;
        let bitmap = decoder.GetSoftwareBitmapAsync()?.get()?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let result = engine.RecognizeAsync(&bitmap)?.get()?;

        let mut out = Vec::new();
        for line in result.Lines()? {
            let text = line.Text()?.to_string_lossy();
            if text.trim().is_empty() {
                continue;
            }
            // 用该行所有单词的外接矩形作为整行 bbox，与旧 PowerShell 脚本一致。
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = 0.0f32;
            let mut max_y = 0.0f32;
            for word in line.Words()? {
                let r = word.BoundingRect()?;
                if r.X < min_x { min_x = r.X; }
                if r.Y < min_y { min_y = r.Y; }
                if r.X + r.Width > max_x { max_x = r.X + r.Width; }
                if r.Y + r.Height > max_y { max_y = r.Y + r.Height; }
            }
            if min_x == f32::MAX {
                continue;
            }
            out.push(Line {
                text,
                x: min_x.round() as i32,
                y: min_y.round() as i32,
                w: (max_x - min_x).round() as i32,
                h: (max_y - min_y).round() as i32,
            });
        }
        Ok(out)
    })();

    lines.map_err(|e| format!("WinRT OCR 失败: {e}"))
}

impl Drop for Ocr {
    fn drop(&mut self) {
        // 进程内 OCR 无子进程可杀；保留 Drop 仅为接口兼容。
    }
}
