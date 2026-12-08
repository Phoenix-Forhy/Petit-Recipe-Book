//! 通过常驻的 PowerShell 进程调用 Windows 自带 OCR（免装第三方依赖）。

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::vision::Line;

pub struct Ocr {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Ocr {
    pub fn spawn() -> Result<Self, String> {
        let script = std::env::temp_dir().join("prb_ocr.ps1");
        std::fs::write(&script, include_str!("../assets/ocr.ps1"))
            .map_err(|e| format!("写入 OCR 脚本失败: {e}"))?;

        let mut cmd = Command::new("powershell.exe");
        cmd.arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-File")
            .arg(&script)
            .arg("-Serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(|e| format!("启动 OCR 进程失败: {e}"))?;
        let stdin = child.stdin.take().ok_or("OCR stdin 不可用")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("OCR stdout 不可用")?);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    pub fn recognize(&mut self, image: &Path) -> Result<Vec<Line>, String> {
        writeln!(self.stdin, "{}", image.display()).map_err(|e| format!("OCR 写入失败: {e}"))?;
        self.stdin.flush().map_err(|e| format!("OCR 刷新失败: {e}"))?;
        let mut buf = String::new();
        let n = self
            .stdout
            .read_line(&mut buf)
            .map_err(|e| format!("OCR 读取失败: {e}"))?;
        if n == 0 {
            return Err("OCR 进程已退出".into());
        }
        let v: serde_json::Value =
            serde_json::from_str(buf.trim()).map_err(|e| format!("OCR 返回解析失败: {e}"))?;
        if v["ok"].as_bool() != Some(true) {
            return Err(format!("OCR 失败: {}", v["error"].as_str().unwrap_or("unknown")));
        }
        let mut lines = Vec::new();
        if let Some(arr) = v["lines"].as_array() {
            for item in arr {
                lines.push(Line {
                    text: item["text"].as_str().unwrap_or("").to_string(),
                    x: item["x"].as_i64().unwrap_or(0) as i32,
                    y: item["y"].as_i64().unwrap_or(0) as i32,
                    w: item["w"].as_i64().unwrap_or(0) as i32,
                    h: item["h"].as_i64().unwrap_or(0) as i32,
                });
            }
        }
        Ok(lines)
    }
}

impl Drop for Ocr {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}
