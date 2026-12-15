//! メニューバー（Qt 版の main_window_ui_build.build_menu と、ワークスペース・パネル・
//! ヘルプ・新しい版のお知らせのメニュー）。
//!
//! メニューは [`MenuState`] から毎回まるごと組み直す（言語・ショートカット・最近使ったファイル・
//! パネルの表示・ワークスペース・お知らせが変わったとき）。項目の ID は操作の ID
//! （actions.rs、Qt の属性名）か、`recent:3`・`panel:history` のような印。
//!
//! 選んだ項目は主の窓へ `menu-action` の事件（[`MenuAction`]）で送り、画面（shell.js）が
//! 処理する。テキスト入力の中の切り取り・コピーなども画面が見分ける。
//!
//! キーの割り当て：修飾キー（Ctrl・Alt・Shift）付きのキーはメニューの項目に付ける（Qt と同じく
//! メニューに出る）。修飾キーの無いキー（1・A・Delete など）はメニューに付けない。OS の
//! メニューに付けると、テキスト入力に打った文字までメニューが取ってしまうため。それらは画面の
//! キー入力（shortcuts.js）が同じ一覧で受ける。

use crate::actions::{self, Action};
use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use tauri::menu::SubmenuBuilder;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Wry};

/// 画面の側が持つメニューの状態（パネルの表示・切り替えの状態・お知らせ）。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct UiMenuState {
    /// [id, 題名, 表示中か]（パネルの並び順）。
    #[serde(default)]
    pub panels: Vec<(String, String, bool)>,
    /// 切り替えの項目の状態（`a_silhouette` など）。
    #[serde(default)]
    pub checked: HashMap<String, bool>,
}

/// メニューを組むのに要るもの全部。
#[derive(Clone, Debug, Default)]
pub struct MenuState {
    pub language: String,
    /// 操作ごとの今のキー（既定か、設定で変えたもの）。
    pub keys: HashMap<String, Vec<String>>,
    pub recent: Vec<String>,
    pub workspaces: Vec<String>,
    pub active_workspace: Option<String>,
    pub ui: UiMenuState,
    /// 新しい版のお知らせ（版の番号）。
    pub update: Option<String>,
}

/// 画面へ送る `menu-action` の事件。
#[derive(Clone, Debug, Serialize)]
pub struct MenuAction {
    pub id: String,
    /// まだ移していない機能（画面は今は知らせるだけ）。
    pub pending: bool,
}

/// Qt の PortableText のキーを、メニューの accelerator にする。修飾キーが無ければ None。
pub fn accelerator(key: &str) -> Option<String> {
    let parts = split_key(key);
    let (key, mods) = parts.split_last()?;
    if mods.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for m in mods {
        out.push(match m.to_ascii_lowercase().as_str() {
            // Qt の Ctrl は macOS では ⌘（Command）。
            "ctrl" => "CmdOrCtrl",
            // Qt の Meta は macOS では Control。
            "meta" => {
                if cfg!(target_os = "macos") {
                    "Ctrl"
                } else {
                    "Super"
                }
            }
            "alt" => "Alt",
            "shift" => "Shift",
            _ => return None,
        });
    }
    let key = match *key {
        "Return" => "Enter",
        "Del" => "Delete",
        other => other,
    };
    Some(format!("{}+{key}", out.join("+")))
}

/// "Ctrl++" のような最後の "+" をキーとして分ける。
fn split_key(key: &str) -> Vec<&str> {
    if let Some(rest) = key.strip_suffix("++") {
        let mut parts: Vec<&str> = rest.split('+').filter(|s| !s.is_empty()).collect();
        parts.push("+");
        return parts;
    }
    key.split('+').filter(|s| !s.is_empty()).collect()
}

/// メニューの中身（OS のメニューにも、画面に描くメニューにも使う）。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Item {
        id: String,
        label: String,
        enabled: bool,
        /// 切り替えの項目なら今の状態。
        #[serde(skip_serializing_if = "Option::is_none")]
        checked: Option<bool>,
        /// メニューに出すキー（Qt の PortableText。修飾キー付きのものだけ）。
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    Separator,
    Submenu {
        label: String,
        items: Vec<Node>,
    },
}

fn item(id: impl Into<String>, label: impl Into<String>, enabled: bool) -> Node {
    Node::Item {
        id: id.into(),
        label: label.into(),
        enabled,
        checked: None,
        key: None,
    }
}

fn check(id: impl Into<String>, label: impl Into<String>, checked: bool) -> Node {
    Node::Item {
        id: id.into(),
        label: label.into(),
        enabled: true,
        checked: Some(checked),
        key: None,
    }
}

struct Builder<'a> {
    state: &'a MenuState,
}

impl Builder<'_> {
    fn t(&self, text: &str) -> String {
        tr(&self.state.language, text)
    }

    fn action(&self, id: &str) -> Node {
        let action: &Action = actions::find(id).expect("一覧に無い操作");
        let key = self
            .state
            .keys
            .get(id)
            .and_then(|keys| keys.first())
            .filter(|k| accelerator(k).is_some())
            .cloned();
        let checked = action
            .checkable
            .then(|| self.state.ui.checked.get(id).copied().unwrap_or(false));
        Node::Item {
            id: id.to_string(),
            label: self.t(action.label),
            enabled: true,
            checked,
            key,
        }
    }

    /// 項目の並び（"-" は区切り、"recent" は最近使ったファイルの小メニュー、"export" は
    /// ファイル › 書き出しの小メニュー）。
    fn submenu(&self, title: &str, ids: &[&str]) -> Node {
        let items = ids
            .iter()
            .map(|id| match *id {
                "-" => Node::Separator,
                "recent" => self.recent(),
                "export" => self.submenu(
                    "書き出し",
                    &[
                        "a_save",
                        "a_export_png_seq",
                        "a_export_shadow",
                        "a_export_psd",
                    ],
                ),
                id => self.action(id),
            })
            .collect();
        Node::Submenu {
            label: self.t(title),
            items,
        }
    }

    /// ファイル › 最近使用したファイル（main_window_project_io.fill_recent_menu）。
    fn recent(&self) -> Node {
        let mut items = Vec::new();
        if self.state.recent.is_empty() {
            items.push(item("recent:none", self.t("（なし）"), false));
        } else {
            for (index, path) in self.state.recent.iter().enumerate() {
                let name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                let n = index + 1;
                // Qt の「&1  名前」の番号（10 番目は 0）。
                let label = if n <= 10 {
                    format!("{}  {name}", n % 10)
                } else {
                    name
                };
                items.push(item(format!("recent:{index}"), label, true));
            }
            items.push(Node::Separator);
            items.push(item("recent:clear", self.t("一覧を消去"), true));
        }
        Node::Submenu {
            label: self.t("最近使用したファイル"),
            items,
        }
    }

    /// ワークスペース（main_window_workspace.refresh_menu）。
    fn workspace(&self) -> Node {
        let s = self.state;
        let mut items = vec![
            item("workspace:save", self.t("現在の配置を保存…"), true),
            Node::Separator,
        ];
        let active = s
            .active_workspace
            .as_ref()
            .filter(|a| s.workspaces.contains(a));
        items.push(check(
            "workspace:default",
            self.t("初期設定"),
            active.is_none(),
        ));
        if !s.workspaces.is_empty() {
            for (index, name) in s.workspaces.iter().enumerate() {
                items.push(check(
                    format!("workspace:{index}"),
                    name.clone(),
                    Some(name) == active,
                ));
            }
            items.push(Node::Separator);
            items.push(item(
                "workspace:manage",
                self.t("ワークスペースを管理…"),
                true,
            ));
        }
        Node::Submenu {
            label: self.t("ワークスペース"),
            items,
        }
    }

    /// パネル（各パネルの toggleViewAction）。
    fn panels(&self) -> Node {
        let items = self
            .state
            .ui
            .panels
            .iter()
            .filter(|(id, _, _)| id != "canvas")
            .map(|(id, title, visible)| check(format!("panel:{id}"), self.t(title), *visible))
            .collect();
        Node::Submenu {
            label: self.t("パネル"),
            items,
        }
    }

    fn help(&self) -> Node {
        Node::Submenu {
            label: self.t("ヘルプ"),
            items: vec![
                item("help:check_update", self.t("更新を確認…"), true),
                Node::Separator,
                item("help:about", self.t("バージョン情報…"), true),
            ],
        }
    }

    /// 新しい版のお知らせ（main_window_update_notice._build_menu。macOS の共通メニューバー
    /// にはボタンを置けないので、Qt と同じくメニューを足す）。
    fn update(&self, latest: &str) -> Node {
        Node::Submenu {
            label: self
                .t("新しいバージョン v{latest} があります")
                .replace("{latest}", latest),
            items: vec![
                item(
                    "update:install",
                    self.t("ダウンロードしてインストール…"),
                    true,
                ),
                item("update:notes", self.t("リリースノートを見る"), true),
                Node::Separator,
                item("update:skip", self.t("この版は知らせない"), true),
            ],
        }
    }

    /// メニューバーの並び（macOS のアプリ名のメニューは含まない）。
    fn menus(&self) -> Vec<Node> {
        let file = self.submenu(
            "ファイル",
            &[
                "a_new",
                "a_open_project",
                "recent",
                "a_open_cut_folder",
                "a_import_images",
                "a_import_genga",
                "a_import_folder",
                "a_import_images_raw",
                "a_import_clip",
                "-",
                "a_save_project",
                "a_save_project_as",
                "-",
                "a_export_cut_folder",
                "a_export_mp4",
                "a_copy_frame",
                "-",
                "export",
            ],
        );
        let mut edit_ids = vec![
            "a_undo",
            "a_redo",
            "-",
            "a_cut",
            "a_copy",
            "a_paste",
            "-",
            "a_silhouette",
            "a_preview_map",
            "a_smooth_display",
            "a_isolate_color",
            "a_clear_color_filter",
            "a_swap_main_sub",
            "a_binarize_layer",
            "a_reconvert_layer",
            "a_tidy_lines",
            "a_remove_dust",
            "-",
            "a_resize",
            "a_pressure",
            "-",
            "a_memo",
            "-",
            "a_color_chart",
            "-",
            "a_shortcuts",
        ];
        // macOS では「環境設定…」はアプリ名のメニューへ移る（Qt の PreferencesRole）。
        if !cfg!(target_os = "macos") {
            edit_ids.push("a_preferences");
        }
        let edit = self.submenu("編集", &edit_ids);
        let auto = self.submenu(
            "自動塗り",
            &[
                "a_auto_paint",
                "-",
                "a_keep_initial_state",
                "a_import_initial_state",
                "a_import_clip_initial_state",
                "a_clear_initial_state",
                "-",
                "a_reference_check",
            ],
        );
        let selection = self.submenu(
            "選択範囲",
            &[
                "a_selection_all",
                "a_selection_clear",
                "a_selection_invert",
                "a_selection_delete",
                "-",
                "a_selection_transform",
                "a_selection_scale",
                "a_selection_mesh",
                "-",
                "a_transform_rotate_left",
                "a_transform_rotate_right",
                "a_transform_mesh_grid",
                "-",
                "a_transform_commit",
                "a_transform_cancel",
            ],
        );
        let animation = self.submenu(
            "アニメーション",
            &[
                "a_prev",
                "a_next",
                "-",
                "a_tl_previous_key",
                "a_tl_next_key",
                "-",
                "a_tl_paste_time_remap",
                "a_tl_copy_time_remap",
            ],
        );
        let mut menus = vec![
            file,
            edit,
            auto,
            selection,
            animation,
            self.workspace(),
            self.panels(),
            self.help(),
        ];
        if let Some(latest) = &self.state.update {
            menus.push(self.update(latest));
        }
        menus
    }
}

// ---- OS のメニュー（macOS） ----

fn native_item(app: &AppHandle, node: &Node) -> tauri::Result<Box<dyn IsMenuItem<Wry>>> {
    Ok(match node {
        Node::Separator => Box::new(PredefinedMenuItem::separator(app)?),
        Node::Item {
            id,
            label,
            enabled,
            checked,
            key,
        } => {
            let accel = key.as_deref().and_then(accelerator);
            match checked {
                Some(on) => Box::new(CheckMenuItem::with_id(
                    app,
                    id,
                    label,
                    *enabled,
                    *on,
                    accel.as_deref(),
                )?),
                None => Box::new(MenuItem::with_id(
                    app,
                    id,
                    label,
                    *enabled,
                    accel.as_deref(),
                )?),
            }
        }
        Node::Submenu { .. } => Box::new(native_submenu(app, node)?),
    })
}

fn native_submenu(app: &AppHandle, node: &Node) -> tauri::Result<Submenu<Wry>> {
    let Node::Submenu { label, items } = node else {
        unreachable!("小メニューではない");
    };
    let built = items
        .iter()
        .map(|n| native_item(app, n))
        .collect::<tauri::Result<Vec<_>>>()?;
    let refs: Vec<&dyn IsMenuItem<Wry>> = built.iter().map(|b| b.as_ref()).collect();
    Submenu::with_items(app, label, true, &refs)
}

/// macOS のアプリ名のメニュー（Qt が PreferencesRole の「環境設定…」を移す先）。
#[cfg(target_os = "macos")]
fn app_menu(app: &AppHandle, builder: &Builder) -> tauri::Result<Submenu<Wry>> {
    let language = &builder.state.language;
    let quit = MenuItem::with_id(
        app,
        "app:quit",
        // .ts に無い言葉（Qt はアプリ名のメニューを OS に任せていた）。
        if language == "en" {
            "Quit PaintMaskAnimator".to_string()
        } else {
            "PaintMaskAnimator を終了".to_string()
        },
        true,
        Some("CmdOrCtrl+Q"),
    )?;
    // macOS が用意する項目も、言葉は自分で渡す（渡さないと日本語でも英語になる）。
    // 日本語は macOS の標準のアプリ（Finder など）と同じ言葉。
    let ja = language != "en";
    let pick = |ja_text: &str, en_text: &str| {
        if ja {
            ja_text.to_string()
        } else {
            en_text.to_string()
        }
    };
    let preferences = native_item(app, &builder.action("a_preferences"))?;
    SubmenuBuilder::new(app, "PaintMaskAnimator")
        .item(preferences.as_ref())
        .separator()
        .services_with_text(pick("サービス", "Services"))
        .separator()
        .hide_with_text(pick("PaintMaskAnimatorを非表示", "Hide PaintMaskAnimator"))
        .hide_others_with_text(pick("ほかを非表示", "Hide Others"))
        .show_all_with_text(pick("すべてを表示", "Show All"))
        .separator()
        .item(&quit)
        .build()
}

/// 画面に描くメニューの今の中身（Windows）。画面が起動したときに取りに来る。
static MODEL: std::sync::Mutex<Vec<Node>> = std::sync::Mutex::new(Vec::new());

/// 画面に描くメニューの今の中身。
#[tauri::command]
pub fn menu_model() -> Vec<Node> {
    MODEL.lock().unwrap().clone()
}

/// 画面に描いたメニューの項目を選んだとき（OS のメニューの on_event と同じ）。
#[tauri::command]
pub fn menu_select(app: AppHandle, id: String) {
    on_event(&app, &id);
}

/// メニューを組み直す。macOS は OS のメニューバーに付ける。Windows は窓の題名の帯に
/// 画面が描く（OS のメニューは題名の帯と別の帯になるため。shell.js の titlebar）。
pub fn install(app: &AppHandle, state: &MenuState) -> tauri::Result<()> {
    let builder = Builder { state };
    let menus = builder.menus();
    if cfg!(target_os = "macos") {
        let menu = Menu::new(app)?;
        #[cfg(target_os = "macos")]
        menu.append(&app_menu(app, &builder)?)?;
        for sub in &menus {
            menu.append(&native_submenu(app, sub)?)?;
        }
        app.set_menu(menu)?;
    } else {
        *MODEL.lock().unwrap() = menus.clone();
        let _ = app.emit_to("main", "menu-model", menus);
    }
    Ok(())
}

/// メニューの項目を選んだとき：画面へ送る。
pub fn on_event(app: &AppHandle, id: &str) {
    let pending = actions::find(id).is_some_and(|a| !a.wired);
    let _ = app.emit_to(
        "main",
        "menu-action",
        MenuAction {
            id: id.to_string(),
            pending,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_qt_keys_to_accelerators() {
        assert_eq!(accelerator("Ctrl+N").as_deref(), Some("CmdOrCtrl+N"));
        assert_eq!(
            accelerator("Ctrl+Shift+S").as_deref(),
            Some("CmdOrCtrl+Shift+S")
        );
        assert_eq!(accelerator("Ctrl++").as_deref(), Some("CmdOrCtrl++"));
        assert_eq!(accelerator("Ctrl+,").as_deref(), Some("CmdOrCtrl+,"));
        assert_eq!(accelerator("Shift+E").as_deref(), Some("Shift+E"));
        assert_eq!(accelerator("1"), None);
        assert_eq!(accelerator("Delete"), None);
        assert_eq!(accelerator(""), None);
    }

    #[test]
    fn menu_items_name_known_actions() {
        // 組み立てに使う ID がすべて一覧にある（無ければ組み立てで止まる）。
        for id in [
            "a_new",
            "a_import_genga",
            "a_export_mp4",
            "a_color_chart",
            "a_tl_copy_time_remap",
            "a_transform_cancel",
            "a_reference_check",
        ] {
            assert!(actions::find(id).is_some(), "{id}");
        }
    }
}
