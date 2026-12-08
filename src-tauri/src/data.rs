//! 运行期从 web/data 读取的辅助信息（目前只有图鉴分组名，用来纠 OCR 误读）。

use std::path::PathBuf;

/// 找不到数据文件时的兜底分组名（与当前数据集的 tags 取值一致）
const FALLBACK_GROUPS: [&str; 11] = [
    "荤素菜", "甜点", "素菜", "饮品", "烧烤", "炖菜", "汤羹", "荤菜", "炒菜", "炸物", "主食",
];

pub fn web_root() -> PathBuf {
    if let Ok(p) = std::env::var("PRB_WEB") {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe() {
        let dir = exe.parent().unwrap_or(&exe).to_path_buf();
        for cand in [
            dir.join("web"),
            dir.join("resources").join("web"),
            dir.join("..").join("web"),
            dir.join("..").join("Resources").join("web"),
        ] {
            if cand.join("index.html").exists() {
                return cand;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../web")
}

/// 图鉴可能的全部分组名：取数据里出现过的 tags。
pub fn canonical_groups() -> Vec<String> {
    let path = web_root().join("data").join("recipes.json");
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            let mut out: Vec<String> = Vec::new();
            if let Some(list) = v["recipes"].as_array() {
                for r in list {
                    if let Some(tags) = r["tags"].as_array() {
                        for t in tags {
                            if let Some(s) = t.as_str() {
                                let s = s.trim();
                                if !s.is_empty() && !out.iter().any(|x| x == s) {
                                    out.push(s.to_string());
                                }
                            }
                        }
                    }
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    FALLBACK_GROUPS.iter().map(|s| s.to_string()).collect()
}

fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// 把 OCR 读歪的分组名纠到规范名。只接受编辑距离 ≤1 的结果，避免乱认。
/// 同为首字命中的候选优先（例如「炖采」认作「炖菜」而不是「素菜」）。
pub fn snap_group(raw: &str, canon: &[String]) -> Option<String> {
    if canon.iter().any(|c| c == raw) {
        return Some(raw.to_string());
    }
    let first = raw.chars().next();
    let mut best: Option<(u8, usize, &String)> = None;
    for c in canon {
        let d = lev(raw, c);
        if d > 1 {
            continue;
        }
        let same_first = if c.chars().next() == first { 0u8 } else { 1u8 };
        let key = (same_first, d);
        if best.map(|(f, bd, _)| key < (f, bd)).unwrap_or(true) {
            best = Some((same_first, d, c));
        }
    }
    best.map(|(_, _, c)| c.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_works() {
        let canon: Vec<String> = FALLBACK_GROUPS.iter().map(|s| s.to_string()).collect();
        assert_eq!(snap_group("炖采", &canon).as_deref(), Some("炖菜"));
        assert_eq!(snap_group("炒菜", &canon).as_deref(), Some("炒菜"));
        assert_eq!(snap_group("炒莱", &canon).as_deref(), Some("炒菜"));
        assert_eq!(snap_group("炸物xx", &canon), None);
    }
}
