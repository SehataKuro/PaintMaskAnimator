//! 思わぬエラーの記録と知らせ（Qt 版の `__main__._show_unhandled_exception` と `crash.log`）。
//!
//! - Rust の panic：panic hook が設定のフォルダーの `crash.log` に書き、画面へ `app-error`
//!   を送る。画面は Qt 版と同じ知らせ（記録した場所つき）を出す。
//! - 画面（JavaScript）の思わぬエラー：画面が [`report_ui_error`] を呼んで同じく書く。
//! - panic のあと、アプリがそのまま落ちることがある（メインスレッドの panic は止まる）。
//!   そのときは知らせを出せないので、次に開いたとき [`error_log_pending`] で知らせる。
//!   どこまで知らせたかは `crash.seen`（知らせたときの `crash.log` の大きさ）で覚える。

use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::Emitter;

const FILE: &str = "crash.log";
const OLD: &str = "crash.log.1";
const SEEN: &str = "crash.seen";
/// これより大きくなったら `crash.log.1` へ回す（Qt 版の app.log と同じ 1MB）。
const LIMIT: u64 = 1_000_000;
/// 1 件の区切り（Qt 版と同じ形）。
const HEADER: &str = "\n===== ";

/// 記録するフォルダー（起動のときに決める）。
static DIR: OnceLock<PathBuf> = OnceLock::new();

/// 画面へ送る知らせ。
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Notice {
    /// 記録したファイル（書けなかったら空）。
    pub path: String,
    /// エラーの短い説明。
    pub message: String,
}

/// `crash.log` に 1 件書き足し、書いたファイルを返す。書けなければ None。
pub fn append(dir: &Path, details: &str) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(FILE);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = std::fs::rename(&path, dir.join(OLD));
        let _ = std::fs::remove_file(dir.join(SEEN));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok()?;
    write!(
        file,
        "{HEADER}{} UTC =====\n{}\n",
        stamp(),
        details.trim_end()
    )
    .ok()?;
    Some(path)
}

/// ここまでの記録は知らせた、と覚える。
pub fn mark_seen(dir: &Path) {
    let length = std::fs::metadata(dir.join(FILE)).map_or(0, |m| m.len());
    let _ = std::fs::write(dir.join(SEEN), length.to_string());
}

/// まだ知らせていない記録があれば、そのうち最後の 1 件。知らせたことにする。
pub fn pending(dir: &Path) -> Option<Notice> {
    let path = dir.join(FILE);
    let text = std::fs::read(&path).ok()?;
    let seen: usize = std::fs::read_to_string(dir.join(SEEN))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    mark_seen(dir);
    if text.len() <= seen {
        return None;
    }
    let text = String::from_utf8_lossy(&text);
    let last = text
        .rfind(HEADER)
        .map_or(&text[..], |i| &text[i + HEADER.len()..]);
    // 時刻の行のあと、最初の行（エラーの説明）。
    let message = last.lines().nth(1).unwrap_or("").to_string();
    Some(Notice {
        path: path.display().to_string(),
        message,
    })
}

/// いまの時刻（UTC）を `2026-12-03 12:34:56` の形で。
fn stamp() -> String {
    let pma_core::project::zip::ZipTime(y, mo, d, h, mi, s) = crate::session::zip_time_now();
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
}

/// panic を記録して画面へ知らせる（起動のときに 1 度呼ぶ）。
pub fn install(app: &tauri::AppHandle) {
    let Ok(dir) = crate::prefs::config_dir(app) else {
        return;
    };
    let _ = DIR.set(dir.clone());
    let app = app.clone();
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        // 知らせの文はエラーの文と場所（`panicked at` の行より読みやすい）。
        let what = info.payload_as_str().unwrap_or("panic");
        let message = match info.location() {
            Some(at) => format!("{what}（{}:{}）", at.file(), at.line()),
            None => what.to_string(),
        };
        let details = format!(
            "{message}\n\n{info}\n\n{}",
            std::backtrace::Backtrace::force_capture()
        );
        let path = append(&dir, &details).map(|p| p.display().to_string());
        let notice = Notice {
            path: path.unwrap_or_default(),
            message,
        };
        // panic した所が窓の中の錠を持っていると、ここで送ると止まる。別のスレッドから送る。
        let app = app.clone();
        std::thread::spawn(move || {
            let _ = app.emit("app-error", notice);
        });
    }));
}

/// 画面の思わぬエラーを記録する。記録したファイル（書けなければ None）。
#[tauri::command]
pub fn report_ui_error(message: String, stack: String) -> Option<String> {
    let dir = DIR.get()?;
    let path = append(dir, &format!("画面のエラー：{message}\n\n{stack}"))?;
    mark_seen(dir);
    Some(path.display().to_string())
}

/// 前に開いたとき、知らせないまま終わったエラー（落ちたときなど）。
#[tauri::command]
pub fn error_log_pending() -> Option<Notice> {
    pending(DIR.get()?)
}

/// panic の知らせを画面が出した。
#[tauri::command]
pub fn error_log_seen() {
    if let Some(dir) = DIR.get() {
        mark_seen(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pma-error-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn appends_entries_and_tells_only_new_ones() {
        let dir = temp("pending");
        assert_eq!(pending(&dir), None);
        let path = append(&dir, "最初のエラー\n詳しいこと").unwrap();
        append(&dir, "次のエラー\n  at foo").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches(HEADER).count(), 2, "{text}");
        assert!(text.contains("最初のエラー\n詳しいこと"));
        // 知らせていない記録のうち最後の 1 件。2 度目は出さない。
        let notice = pending(&dir).unwrap();
        assert_eq!(notice.message, "次のエラー");
        assert_eq!(notice.path, path.display().to_string());
        assert_eq!(pending(&dir), None);
        // 画面で知らせたものは、次に開いたときに出さない。
        append(&dir, "その場で知らせたエラー").unwrap();
        mark_seen(&dir);
        assert_eq!(pending(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_large_log_is_rotated() {
        let dir = temp("rotate");
        append(&dir, &"x".repeat(LIMIT as usize + 1)).unwrap();
        append(&dir, "新しいエラー").unwrap();
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("新しいエラー") && !text.contains("xxxx"));
        assert!(dir.join(OLD).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
