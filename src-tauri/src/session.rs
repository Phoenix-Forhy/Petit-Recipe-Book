//! 扫描会话：置顶窗口 → 逐屏抓帧 OCR → 滚动 → 拼接 → 用组头计数自校准判三态。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde::Serialize;

use crate::ocr::Ocr;
use crate::vision::{self, Geometry};
use crate::win;

#[derive(Serialize, Clone)]
pub struct Progress {
    pub stage: &'static str,
    pub frame: u32,
    pub cells: usize,
    pub groups: usize,
    pub note: String,
}

#[derive(Serialize, Clone)]
pub struct CellOut {
    pub idx: u32,
    pub col: usize,
    pub name: Option<String>,
    /// 0=未知 1=已知未解锁 2=已解锁
    pub state: u8,
    pub score: f32,
    pub conf: f32,
}

#[derive(Serialize, Clone)]
pub struct GroupOut {
    pub name: String,
    pub unlocked: u32,
    pub total: u32,
    pub cells: Vec<CellOut>,
    pub note: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct ScanOut {
    pub top_unlocked: Option<u32>,
    pub top_total: Option<u32>,
    pub groups: Vec<GroupOut>,
    pub warnings: Vec<String>,
    pub frames: u32,
    pub elapsed_ms: u64,
}

struct Raw {
    group: String,
    col: usize,
    row: usize,
    score: f32,
    name: Option<String>,
}

fn emit<F: Fn(Progress)>(cb: &F, stage: &'static str, frame: u32, cells: usize, groups: usize, note: &str) {
    cb(Progress {
        stage,
        frame,
        cells,
        groups,
        note: note.to_string(),
    });
}

pub fn run<F: Fn(Progress)>(on_progress: F, cancel: Arc<AtomicBool>) -> Result<ScanOut, String> {
    let t0 = Instant::now();
    let game = win::find_game().ok_or("没有找到 PetitPlanet.exe 的窗口，请先打开游戏的万象图鉴界面")?;
    win::focus(game.hwnd);
    win::sleep_ms(280);

    let area = win::client_box(game.hwnd).ok_or("读取游戏窗口尺寸失败")?;
    if area.h < 400 {
        return Err("游戏窗口太小，至少 720p 再试".into());
    }
    let scale = area.w as f32 / vision::REF_W;

    emit(&on_progress, "定位窗口", 0, 0, 0, &format!("{}×{}", area.w, area.h));

    // 光标停在列表区中央，滚轮才会作用于列表
    win::move_cursor(
        area.x + area.w / 2,
        area.y + (area.h as f32 * 0.42) as i32,
    );
    win::sleep_ms(160);

    emit(&on_progress, "回到顶部", 0, 0, 0, "向上滚到底");
    for _ in 0..16 {
        win::wheel(3);
        win::sleep_ms(55);
    }
    win::sleep_ms(520);

    let mut ocr = Ocr::spawn()?;
    let frame_path = std::env::temp_dir().join("prb_frame.png");
    // OCR 会把「炖菜」读成「炖采」，用数据里的分组名纠回来，否则同组会被拆成两组
    let canon = crate::data::canonical_groups();

    let mut raws: Vec<Raw> = Vec::new();
    let mut headers: Vec<(String, u32, u32, f32)> = Vec::new();
    let mut top: Option<(u32, u32)> = None;
    let mut geom: Option<Geometry> = None;
    let mut acc = 0.0f32;
    let mut prev: Option<(Vec<u8>, i32, i32)> = None;
    let mut still = 0u32;
    let mut frames = 0u32;
    let mut warnings: Vec<String> = Vec::new();

    for _ in 0..60 {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消".into());
        }
        if !win::foreground_is(game.hwnd) {
            return Err("扫描过程中游戏失去焦点，已停止（请不要切换窗口）".into());
        }
        let (px, w, h) = win::capture(game.hwnd)?;
        image::save_buffer(&frame_path, &px, w as u32, h as u32, image::ColorType::Rgba8)
            .map_err(|e| format!("保存截图失败: {e}"))?;

        if let Some((ppx, pw, ph)) = prev.as_ref() {
            let dy = vision::estimate_dy(ppx, *pw, *ph, &px, w, h);
            acc += dy;
            if dy.abs() < 3.0 * scale {
                still += 1;
            } else {
                still = 0;
            }
        }

        emit(&on_progress, "识别中", frames, raws.len(), headers.len(), "调用系统 OCR");

        let lines = match ocr.recognize(&frame_path) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("第 {} 帧 OCR 失败：{e}", frames + 1));
                Vec::new()
            }
        };
        let analysis = vision::analyze(&px, w, h, &lines, geom.as_ref());
        if frames == 0 && analysis.groups.is_empty() {
            // 第一屏就没看到组头，多半是没停在图鉴页；立刻停手，别把游戏界面乱滚一通
            let keep = std::env::temp_dir().join("prb_first_frame.png");
            let _ = std::fs::copy(&frame_path, &keep);
            return Err(format!(
                "第一屏没有识别到图鉴分组标题（如「炒菜 4/9」）。请确认：游戏停在万象收藏→菜肴→网格视图，左侧分组在第一组。首屏截图：{}",
                keep.display()
            ));
        }
        if geom.is_none() && analysis.geom.fits > 0 {
            // 首帧拟合成功，后续帧沿用，保证同一次扫描里行号口径一致
            emit(
                &on_progress,
                "校准网格",
                frames,
                raws.len(),
                headers.len(),
                &format!(
                    "列距 {:.1} 行距 {:.1} 列数 {}",
                    analysis.geom.col_pitch, analysis.geom.row_pitch, analysis.geom.cols
                ),
            );
            if let Some(n) = &analysis.geom_note {
                warnings.push(n.clone());
            }
            geom = Some(analysis.geom.clone());
        }
        let mut name_fix: HashMap<String, String> = HashMap::new();
        for g in &analysis.groups {
            if let Some(c) = crate::data::snap_group(&g.name, &canon) {
                if c != g.name {
                    name_fix.insert(g.name.clone(), c);
                }
            }
        }
        let fix = |s: &str| -> String {
            name_fix
                .get(s)
                .cloned()
                .unwrap_or_else(|| s.to_string())
        };

        if let Some(t) = analysis.top {
            top = Some(t);
        }
        for g in &analysis.groups {
            let gname = fix(&g.name);
            let gy = g.header_y + acc;
            match headers.iter_mut().find(|x| x.0 == gname) {
                Some(item) => {
                    item.1 = g.unlocked;
                    item.2 = g.total;
                    item.3 = gy;
                }
                None => headers.push((gname, g.unlocked, g.total, gy)),
            }
        }
        for c in &analysis.cells {
            let gname = fix(&c.group);
            let score = c.sat + c.sat_shadow * 0.5;
            let existing = raws
                .iter_mut()
                .find(|r| r.group == gname && r.col == c.col && r.row == c.row);
            match existing {
                Some(r) => {
                    if r.name.is_none() && c.name.is_some() {
                        r.name = c.name.clone();
                    }
                    if score > r.score {
                        r.score = score;
                    }
                }
                None => raws.push(Raw {
                    group: gname,
                    col: c.col,
                    row: c.row,
                    score,
                    name: c.name.clone(),
                }),
            }
        }

        frames += 1;
        let total: u32 = headers.iter().map(|h| h.2).sum();
        let got = raws.len() as u32;
        emit(&on_progress, "识别中", frames, raws.len(), headers.len(), "滚动下一屏");

        if total > 0 && got as u32 >= total && still == 0 {
            // 已经收满还能继续滚，继续扫；收满且到底就停
        }
        prev = Some((px, w, h));

        win::wheel(-3);
        win::sleep_ms(430);

        let done = total > 0 && got >= total && still >= 1;
        if still >= 2 || done {
            break;
        }
    }

    headers.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap());
    let cols = geom.as_ref().map(|g| g.cols).unwrap_or(vision::COLS).max(1);

    let mut groups: Vec<GroupOut> = Vec::new();
    for (name, unlocked, total, _gy_h) in &headers {
        let mut cells: Vec<CellOut> = Vec::new();
        let mut named: Vec<(u32, String, f32, usize)> = Vec::new();
        for r in raws.iter().filter(|r| &r.group == name) {
            let idx = r.row as u32 * cols as u32 + r.col as u32;
            if idx >= *total {
                continue;
            }
            if let Some(n) = &r.name {
                named.push((idx, n.clone(), r.score, r.col));
            } else {
                cells.push(CellOut {
                    idx,
                    col: r.col,
                    name: None,
                    state: 0,
                    score: r.score,
                    conf: 1.0,
                });
            }
        }

        let note = if named.len() < *total as usize {
            Some(format!("{} 格未识别出名称，按未知处理", *total as usize - named.len()))
        } else {
            None
        };

        let mut ordered = named.clone();
        ordered.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
        let k = (*unlocked as usize).min(ordered.len());
        let thr = if k > 0 && k < ordered.len() {
            (ordered[k - 1].2 + ordered[k].2) / 2.0
        } else if k == 0 {
            ordered.first().map(|x| x.2 - 0.05).unwrap_or(0.0)
        } else {
            ordered.last().map(|x| x.2 + 0.05).unwrap_or(0.0)
        };
        if k < *unlocked as usize {
            warnings.push(format!(
                "「{name}」组头显示已解锁 {unlocked} 道，但只识别到 {} 个菜名",
                ordered.len()
            ));
        }

        for (rank, (idx, nm, score, col)) in ordered.iter().enumerate() {
            let state = if rank < k { 2 } else { 1 };
            let conf = ((score - thr).abs() / 0.06).clamp(0.0, 1.0);
            cells.push(CellOut {
                idx: *idx,
                col: *col,
                name: Some(nm.clone()),
                state,
                score: *score,
                conf,
            });
        }

        cells.sort_by_key(|c| c.idx);
        cells.dedup_by_key(|c| c.idx);
        groups.push(GroupOut {
            name: name.clone(),
            unlocked: *unlocked,
            total: *total,
            cells,
            note,
        });
    }

    let sum_unlocked: u32 = groups
        .iter()
        .map(|g| g.cells.iter().filter(|c| c.state == 2).count() as u32)
        .sum();
    if let Some((u, t)) = top {
        if u != sum_unlocked {
            warnings.push(format!(
                "顶部显示已解锁 {u}/{t}，本地判定合计 {sum_unlocked}，请核对结果"
            ));
        }
    }
    let sum_total: u32 = groups.iter().map(|g| g.total).sum();
    if let Some((_, t)) = top {
        if sum_total != t {
            warnings.push(format!("各组总数合计 {sum_total}，与顶部总数 {t} 不一致"));
        }
    }

    Ok(ScanOut {
        top_unlocked: top.map(|x| x.0),
        top_total: top.map(|x| x.1),
        groups,
        warnings,
        frames,
        elapsed_ms: t0.elapsed().as_millis() as u64,
    })
}

#[allow(dead_code)]
fn unused(_: BTreeMap<String, u32>) {}
