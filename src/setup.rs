//! First-run CWA setup. Authentication is read-only until the form commits.
use std::io::stdout;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use unicode_width::UnicodeWidthStr;

use crate::network::{
    collections::{resolve, Collection},
    server_url, NetworkClient,
};
use crate::ui::{fill_background, Palette};
use crate::{bookshelf, ReaderConfig};

pub fn first_run(config: &ReaderConfig) -> bool {
    config.bookshelf_dir.is_none()
        && config.network_library.url.is_none()
        && config.network_library.env_file.is_none()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Server,
    User,
    Password,
    Folder,
    Remember,
    Sync,
    Interval,
    Shelf,
    Submit,
}
const FIELDS: [Field; 9] = [
    Field::Server,
    Field::User,
    Field::Password,
    Field::Folder,
    Field::Remember,
    Field::Sync,
    Field::Interval,
    Field::Shelf,
    Field::Submit,
];
enum Action {
    Continue,
    Submit,
}

// Neither Debug nor Serialize: the password only travels to the HTTPS client.
struct Form {
    server: String,
    user: String,
    password: String,
    folder: String,
    remember: bool,
    sync: bool,
    seconds: String,
    shelf: String,
    focus: Field,
    replace: bool,
    error: String,
}

impl Form {
    fn new(config: &ReaderConfig) -> Self {
        let n = &config.network_library;
        Self {
            server: n.url.clone().unwrap_or_default(),
            user: n.username.clone().unwrap_or_else(|| "ruo".into()),
            password: String::new(),
            folder: config
                .bookshelf_dir
                .as_ref()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_else(|| "~/Books".into()),
            remember: cfg!(windows),
            sync: n.url.is_none() || n.kosync_interval_seconds.is_some(),
            seconds: n.kosync_interval_seconds.unwrap_or(60).to_string(),
            shelf: n.collection.clone().unwrap_or_else(|| "rated".into()),
            focus: if n.url.as_deref().unwrap_or_default().trim().is_empty() {
                Field::Server
            } else {
                Field::User
            },
            replace: true,
            error: String::new(),
        }
    }

    fn draft(&self, current: &ReaderConfig) -> Result<ReaderConfig> {
        let mut next = current.clone();
        let server = server_url(self.server.trim())?;
        ensure!(server.scheme() == "https", "请使用 HTTPS 书库地址。");
        ensure!(
            !server.path().ends_with("/kosync/opds"),
            "请输入书库首页或 /opds 地址。"
        );
        let user = self.user.trim();
        ensure!(
            !user.is_empty() && !user.contains(':') && !user.chars().any(char::is_control),
            "请填写有效的 CWA 用户名。"
        );
        let value = self.folder.trim().trim_matches('"');
        ensure!(!value.is_empty(), "请选择本地书架目录。");
        let folder = match value
            .strip_prefix("~/")
            .or_else(|| value.strip_prefix("~\\"))
        {
            Some(rest) => dirs::home_dir()
                .context("找不到用户目录，请填写完整路径。")?
                .join(rest),
            None => PathBuf::from(value),
        };
        ensure!(
            !folder.exists() || folder.is_dir(),
            "书架路径已被文件占用。"
        );
        next.bookshelf_dir = Some(folder);
        let n = &mut next.network_library;
        let previous = n.url.as_deref().and_then(|s| server_url(s).ok());
        let changed = previous.as_ref() != Some(&server) || n.username.as_deref() != Some(user);
        if previous.is_some_and(|old| old.origin() != server.origin()) {
            n.ca_certificate = None;
        }
        n.url = Some(server.to_string());
        n.username = Some(user.into());
        n.enabled = true;
        n.guided = true;
        n.env_file = None;
        n.kosync_interval_seconds = if self.sync {
            Some(
                self.seconds
                    .parse::<u64>()
                    .ok()
                    .filter(|s| (10..=86400).contains(s))
                    .context("同步间隔须为 10 到 86400 秒的整数。")?,
            )
        } else {
            None
        };
        // Shelf numbers are scoped to an account and server.
        n.collection = Some(if changed && self.shelf.contains(':') {
            "rated".into()
        } else {
            self.shelf.clone()
        });
        Ok(next)
    }

    fn move_focus(&mut self, back: bool) {
        let mut i = self.focus as usize;
        loop {
            i = if back {
                (i + FIELDS.len() - 1) % FIELDS.len()
            } else {
                (i + 1) % FIELDS.len()
            };
            self.focus = FIELDS[i];
            if !(self.focus == Field::Interval && !self.sync
                || self.focus == Field::Remember && !cfg!(windows))
            {
                break;
            }
        }
        self.replace = self.focus != Field::Password;
    }

    fn edit(&mut self, text: &str) {
        if text.chars().any(char::is_control) {
            return;
        }
        let field = match self.focus {
            Field::Server => &mut self.server,
            Field::User => &mut self.user,
            Field::Password => &mut self.password,
            Field::Folder => &mut self.folder,
            Field::Interval => &mut self.seconds,
            _ => return,
        };
        if self.replace {
            field.clear();
        }
        self.replace = false;
        if field.len() + text.len() <= 4096 {
            field.push_str(text);
        }
        if matches!(self.focus, Field::Server | Field::User) {
            self.password.clear();
        }
        self.error.clear();
    }

    fn key(&mut self, key: KeyEvent) -> Action {
        let toggle = matches!(self.focus, Field::Remember | Field::Sync | Field::Shelf);
        match key.code {
            KeyCode::Enter if matches!(self.focus, Field::Password | Field::Submit) => {
                return Action::Submit
            }
            KeyCode::BackTab | KeyCode::Up => self.move_focus(true),
            KeyCode::Tab | KeyCode::Down | KeyCode::Enter => self.move_focus(false),
            KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if toggle => match self.focus {
                Field::Remember => self.remember = !self.remember,
                Field::Sync => self.sync = !self.sync,
                Field::Shelf => {
                    let reverse = key.code == KeyCode::Left;
                    self.shelf = match (self.shelf.as_str(), reverse) {
                        ("rated", false) | ("all", true) => "new",
                        ("new", false) | ("rated", true) => "all",
                        _ => "rated",
                    }
                    .into();
                }
                _ => {}
            },
            KeyCode::Backspace => {
                self.replace = false;
                match self.focus {
                    Field::Server => {
                        self.server.pop();
                        self.password.clear();
                    }
                    Field::User => {
                        self.user.pop();
                        self.password.clear();
                    }
                    Field::Folder => {
                        self.folder.pop();
                    }
                    Field::Password => {
                        self.password.pop();
                    }
                    Field::Interval => {
                        self.seconds.pop();
                    }
                    _ => {}
                }
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.replace = true;
                self.edit("");
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.edit(&c.to_string())
            }
            _ => {}
        }
        Action::Continue
    }

    fn value(&self, field: Field) -> (&'static str, String) {
        match field {
            Field::Server => ("服务器", self.server.clone()),
            Field::User => ("用户名", self.user.clone()),
            Field::Password => (
                "密码",
                if self.password.is_empty() {
                    if self.remember {
                        "输入密码，已保存时可留空"
                    } else {
                        "输入密码"
                    }
                    .to_string()
                } else {
                    "•".repeat(self.password.chars().count().min(32))
                },
            ),
            Field::Folder => ("本地书架", self.folder.clone()),
            Field::Remember => (
                "保存登录",
                if !cfg!(windows) {
                    "仅本次会话"
                } else if self.remember {
                    "[x] Windows 凭据管理器"
                } else {
                    "[ ] 仅本次，移除此账号已存密码"
                }
                .into(),
            ),
            Field::Sync => (
                "自动同步",
                if self.sync {
                    "[x] 打开书籍、定时、退出时"
                } else {
                    "[ ] 关闭"
                }
                .into(),
            ),
            Field::Interval => (
                "同步间隔",
                if self.sync {
                    format!("{} 秒", self.seconds)
                } else {
                    "—".into()
                },
            ),
            Field::Shelf => (
                "默认书单",
                match self.shelf.as_str() {
                    "rated" => "‹ 高分书单 ›".into(),
                    "new" => "‹ 最近上新 · 50 本 ›".into(),
                    "all" => "‹ 全部书籍 ›".into(),
                    key => format!("‹ 当前书单 · {key} ›"),
                },
            ),
            Field::Submit => ("", " 确认并打开书架 ".into()),
        }
    }

    fn draw(&self, frame: &mut ratatui::Frame<'_>, palette: Palette, busy: bool) {
        fill_background(frame, palette);
        let area = frame.area();
        let w = area.width.min(76);
        let h = area.height.min(19);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        if w < 33 || h < 15 {
            frame.render_widget(
                Paragraph::new("请放大终端至 33 × 15 以上，Esc 取消。").wrap(Wrap { trim: true }),
                area,
            );
            return;
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(palette.border())
            .title(Line::styled(" Reader  /  书架设置 ", palette.accent()));
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let mut lines = Vec::new();
        if h >= 18 {
            lines.push(Line::raw(""));
        }
        for f in FIELDS {
            let (name, mut value) = self.value(f);
            let active = self.focus == f;
            let max = usize::from(w) - 17;
            if value.width() > max {
                let mut tail = value.as_str();
                while tail.width() + 1 > max {
                    let Some(first) = tail.chars().next() else {
                        break;
                    };
                    tail = &tail[first.len_utf8()..];
                }
                value = format!("…{tail}");
            }
            let pad = " ".repeat(10 - name.width());
            lines.push(Line::from(vec![
                Span::styled(if active { " › " } else { "   " }, palette.accent()),
                Span::styled(
                    format!("{name}{pad}"),
                    if active {
                        palette.accent()
                    } else {
                        palette.body()
                    },
                ),
                Span::styled(
                    value,
                    if active {
                        palette.selected()
                    } else if f == Field::Submit {
                        palette.success()
                    } else {
                        palette.body()
                    },
                ),
            ]));
        }
        if h >= 17 {
            lines.push(Line::raw(""));
        }
        let hint = match self.focus {
            Field::Password | Field::Submit => "Enter 验证并保存 · Tab 调整选项",
            Field::Shelf | Field::Sync | Field::Remember => "← → 切换选项 · Enter 下一项",
            _ => "直接输入替换 · Enter 下一项",
        };
        lines.push(Line::styled(format!("   {hint}"), palette.accent()));
        lines.push(Line::styled("   ↑ ↓ 移动 · Esc 取消", palette.muted()));
        let top = inner.y + lines.len() as u16;
        frame.render_widget(Paragraph::new(lines), inner);
        let (status, style) = if busy {
            ("正在验证书库和同步设置…", palette.success())
        } else if !self.error.is_empty() {
            (self.error.as_str(), palette.error())
        } else {
            ("高分书架不可用时默认显示最近上新。", palette.muted())
        };
        frame.render_widget(
            Paragraph::new(status)
                .style(style)
                .wrap(Wrap { trim: true }),
            Rect::new(
                inner.x + 2,
                top,
                inner.width - 3,
                inner.bottom().saturating_sub(top),
            ),
        );
    }
}

fn shelf_key(items: &[Collection], key: &str) -> String {
    resolve(items, key)
        .map(|c| c.key.clone())
        .unwrap_or_else(|_| "new".into())
}

fn verify(
    mut draft: ReaderConfig,
    password: String,
    remember: bool,
) -> Result<(ReaderConfig, NetworkClient)> {
    let n = &mut draft.network_library;
    let client = NetworkClient::setup_login(n, password, remember)?;
    let key = n.collection.as_deref().unwrap_or("rated");
    if !matches!(key, "all" | "new") {
        n.collection = Some(shelf_key(&client.collections()?, key));
    }
    Ok((draft, client))
}

fn commit(mut draft: ReaderConfig, client: &NetworkClient, remember: bool) -> Result<ReaderConfig> {
    let folder = draft.bookshelf_dir.as_ref().context("未设置书架目录。")?;
    std::fs::create_dir_all(folder).context("无法创建书架目录。")?;
    let folder = bookshelf::resolve_bookshelf_dir(folder)?;
    tempfile::tempfile_in(&folder).context("书架目录不可写。")?;
    draft.bookshelf_dir = Some(folder);
    client.save_setup(&draft, remember)?;
    Ok(draft)
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = crossterm::execute!(stdout(), DisableBracketedPaste);
        ratatui::restore();
    }
}

pub fn run(config: &mut ReaderConfig) -> Result<Option<NetworkClient>> {
    let mut form = Form::new(config);
    let mut terminal = ratatui::init();
    let _restore = Restore;
    crossterm::execute!(stdout(), EnableBracketedPaste)?;
    let palette = Palette::for_reading_theme(config.reading_theme);
    let mut pending: Option<mpsc::Receiver<Result<(ReaderConfig, NetworkClient)>>> = None;
    loop {
        let busy = pending.is_some();
        let viewport = terminal.draw(|frame| form.draw(frame, palette, busy))?.area;
        let too_small = viewport.width < 33 || viewport.height < 15;
        if let Some(rx) = &pending {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(anyhow::anyhow!("验证中断，请重试。")))
                }
            };
            if let Some(result) = result {
                pending = None;
                match result.and_then(|(draft, client)| {
                    Ok((commit(draft, &client, form.remember)?, client))
                }) {
                    Ok((saved, client)) => {
                        *config = saved;
                        return Ok(Some(client));
                    }
                    Err(e) => {
                        form.error = format!("{e:#}").replace(char::is_control, " ");
                        form.focus = Field::Password;
                        form.replace = false;
                    }
                }
                continue;
            }
            if !event::poll(Duration::from_millis(80))? {
                continue;
            }
        }
        match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Esc
                    || k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL)
                {
                    return Ok(None);
                }
                if busy || too_small {
                    continue;
                }
                match form.key(k) {
                    Action::Continue => {}
                    Action::Submit => {
                        let draft = match form.draft(config) {
                            Ok(draft) => draft,
                            Err(err) => {
                                form.error = err.to_string();
                                continue;
                            }
                        };
                        let password = std::mem::take(&mut form.password);
                        let remember = form.remember;
                        let (sender, receiver) = mpsc::channel();
                        pending = Some(receiver);
                        std::thread::Builder::new()
                            .name("reader-setup".into())
                            .spawn(move || {
                                let _ = sender.send(verify(draft, password, remember));
                            })?;
                    }
                }
            }
            Event::Paste(s) if !busy && !too_small => form.edit(&s),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;
    use ratatui::{backend::TestBackend, Terminal};

    fn press(form: &mut Form, key: KeyCode) -> Action {
        form.key(KeyEvent::new(key, KeyModifiers::NONE))
    }

    #[test]
    fn only_unconfigured_profiles_need_first_run() {
        assert!(matches!(
            Cli::try_parse_from(["reader", "setup"]).unwrap().command,
            Some(Command::Setup)
        ));
        let mut config = ReaderConfig::default();
        assert!(first_run(&config));
        config.bookshelf_dir = Some("library".into());
        assert!(!first_run(&config));
        config.bookshelf_dir = None;
        config.network_library.url = Some("https://example.test".into());
        assert!(!first_run(&config));
    }

    #[test]
    fn enter_uses_defaults_and_password_stays_out_of_config_and_screen() {
        let c = ReaderConfig::default();
        let mut form = Form::new(&c);
        assert_eq!(form.focus, Field::Server);
        assert!(form.server.is_empty());
        assert!(form.draft(&c).is_err());
        form.edit("https://books.example.test");
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.focus, Field::User);
        press(&mut form, KeyCode::Enter);
        assert_eq!(form.focus, Field::Password);
        form.edit("hidden-fixture");
        let mut term = Terminal::new(TestBackend::new(85, 23)).unwrap();
        term.draw(|f| form.draw(f, Palette::terminal(), false))
            .unwrap();
        let output = term
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(output.contains("••••"));
        assert!(!output.contains("hidden-fixture"));
        assert!(matches!(press(&mut form, KeyCode::Enter), Action::Submit));
        let draft = form.draft(&c).unwrap();
        assert!(!serde_json::to_string(&draft)
            .unwrap()
            .contains("hidden-fixture"));
        assert_eq!(
            draft.bookshelf_dir.unwrap(),
            dirs::home_dir().unwrap().join("Books")
        );
        let n = draft.network_library;
        assert!(n.guided && n.enabled);
        assert_eq!(n.username.as_deref(), Some("ruo"));
        assert_eq!(n.url.as_deref(), Some("https://books.example.test/opds"));
        assert_eq!(n.collection.as_deref(), Some("rated"));
        assert_eq!(n.kosync_interval_seconds, Some(60));
        assert_eq!(form.remember, cfg!(windows));
    }

    #[test]
    fn profile_edit_clears_stale_secret_and_keys_without_mutating_original() {
        let mut config = ReaderConfig::default();
        config.network_library.url = Some("https://a.test/reader/opds".into());
        config.network_library.username = Some("old".into());
        config.network_library.collection = Some("shelf:87".into());
        config.network_library.ca_certificate = Some("private.pem".into());
        config.network_library.env_file = Some("saved.env".into());
        let mut form = Form::new(&config);
        assert_eq!(form.focus, Field::User);
        assert_eq!(form.server, "https://a.test/reader/opds");
        let draft = form.draft(&config).unwrap();
        assert_eq!(
            draft.network_library.collection.as_deref(),
            Some("shelf:87")
        );
        assert!(draft.network_library.kosync_interval_seconds.is_none());
        press(&mut form, KeyCode::Enter);
        form.edit("fixture");
        press(&mut form, KeyCode::Up);
        form.edit("new");
        assert!(form.password.is_empty());
        press(&mut form, KeyCode::Up);
        form.edit("https://b.test/prefix");
        let n = form.draft(&config).unwrap().network_library;
        assert_eq!(n.url.as_deref(), Some("https://b.test/prefix/opds"));
        assert_eq!(n.username.as_deref(), Some("new"));
        assert!(n.env_file.is_none() && n.ca_certificate.is_none());
        assert_eq!(n.collection.as_deref(), Some("rated"));

        assert_eq!(config.network_library.username.as_deref(), Some("old"));
    }

    #[test]
    fn setup_rejects_insecure_servers_and_invalid_intervals() {
        let c = ReaderConfig::default();
        let mut form = Form::new(&c);
        for invalid in [
            "http://a.test",
            "https://a.test/kosync",
            "https://login@a.test",
            "not a URL",
        ] {
            form.server = invalid.into();
            assert!(form.draft(&c).is_err());
        }
        form.server = "https://example.test".into();
        for seconds in ["9", "86401", "0", "abc"] {
            form.seconds = seconds.into();
            assert!(form.draft(&c).is_err());
        }
        form.focus = Field::Sync;
        press(&mut form, KeyCode::Char(' '));
        press(&mut form, KeyCode::Down);
        assert_eq!(form.focus, Field::Shelf);
        press(&mut form, KeyCode::Right);
        let n = form.draft(&c).unwrap().network_library;
        assert_eq!(n.kosync_interval_seconds, None);
        assert_eq!(n.collection.as_deref(), Some("new"));
    }

    #[test]
    fn private_or_ambiguous_rated_shelves_fall_back_to_recent() {
        let rated = Collection {
            key: "magic:2".into(),
            title: "Highly Rated".into(),
        };
        assert_eq!(shelf_key(std::slice::from_ref(&rated), "rated"), "magic:2");
        assert_eq!(shelf_key(&[], "rated"), "new");
        let second = Collection {
            key: "magic:3".into(),
            title: "高分".into(),
        };
        assert_eq!(shelf_key(&[rated, second], "rated"), "new");
    }
}
