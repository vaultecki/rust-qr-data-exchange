// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, image, row, scrollable, space, text, text_input};
use iced::{event, window, Alignment, ContentFit, Element, Font, Length, Size, Subscription, Task, Theme};
use qr_data_exchange::multi_part::{self, Payload, MAX_QR_TEXT_LENGTH};
use qr_data_exchange::{collector::Collector, service};
use rfd::AsyncFileDialog;
use tracing_subscriber::{filter::Targets, prelude::*};

const MAIN_SIZE: Size = Size::new(700.0, 420.0);
const MIN_SIZE: Size = Size::new(560.0, 380.0);
const RESULT_SIZE: Size = Size::new(700.0, 880.0);

fn main() -> iced::Result {
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(Targets::new().with_target("qr_data_exchange", tracing::Level::INFO))
        .init();
    iced::daemon(App::new, App::update, App::view)
        .title(App::title)
        .theme(|_: &App, _| Theme::Light)
        .default_font(Font::with_name("Fira Sans")) // built in, so it looks the same everywhere
        .subscription(App::subscription)
        .run()
}

fn window_icon() -> Option<window::Icon> {
    let icon = ::image::load_from_memory(include_bytes!("../../packaging/icon-256.png")).ok()?.into_rgba8();
    let (width, height) = icon.dimensions();
    window::icon::from_rgba(icon.into_raw(), width, height).ok()
}

/// Windows are always opened in their final size. Resizing them later doesn't work under
/// Wayland: iced isn't told about it and shows its old, stretched content.
fn window_settings(size: Size) -> window::Settings {
    window::Settings {
        size,
        min_size: Some(MIN_SIZE),
        icon: window_icon(),
        // Wayland has no window icons, the desktop finds it through the .desktop file of this name.
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "io.github.vaultecki.RustQRDataExchange".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Generate,
    Read,
}

#[derive(Debug, Clone)]
struct QrPart {
    text: String,
    image: image::Handle,
}

#[derive(Debug, Clone)]
struct DecryptedPart {
    text: String,
    number: usize,
    total: usize,
}

/// Successfully decrypted parts plus the errors of all others.
type LoadResult = (Vec<DecryptedPart>, Vec<String>);

#[derive(Debug, Clone)]
enum Message {
    TabSelected(Tab),
    WindowOpened,
    WindowClosed(window::Id),
    FileHovered(window::Id),
    FileDropped(window::Id, PathBuf),

    GeneratePassword(String),
    RepeatPassword(String),
    BrowseFiles,
    BrowseFolder,
    InputSelected(Option<Vec<PathBuf>>),
    Generate,
    Packed(Result<Payload, String>),
    Encrypt,
    CancelGenerate,
    Generated(Result<Vec<QrPart>, String>),

    ShowPart(usize),
    SaveCurrent,
    SaveAll,
    Saved(Option<Result<String, String>>),
    CloseResult,

    ReadPassword(String),
    TextChanged(String),
    AddText,
    AddFiles,
    PartFilesSelected(Option<Vec<PathBuf>>),
    PartsLoaded(LoadResult),
    ClearParts,
    Decrypt,
    OutputSelected(Option<PathBuf>),
    Decrypted(Result<String, String>),
}

#[derive(Default)]
struct App {
    main_window: Option<window::Id>,
    result_window: Option<window::Id>,

    tab: Tab,
    busy: bool,
    /// Outcome of the last action: message or error.
    status: Option<Result<String, String>>,
    /// Dropped files arrive one by one; the first one replaces the old selection.
    new_drop: bool,

    generate_password: String,
    repeat_password: String,
    selected: Vec<PathBuf>,
    /// Waits for being encrypted, or for the confirmation if that takes long.
    payload: Option<Payload>,
    result: Vec<QrPart>,
    result_status: Option<Result<String, String>>,
    current: usize,

    read_password: String,
    text: String,
    parts: Collector,
    /// Files that were dropped while others were still being loaded.
    waiting: Vec<PathBuf>,
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let (id, open) = window::open(window_settings(MAIN_SIZE));
        let app = Self { main_window: Some(id), ..Self::default() };
        (app, open.map(|_| Message::WindowOpened))
    }

    fn title(&self, id: window::Id) -> String {
        if self.result_window == Some(id) {
            "Generated QR Codes".to_owned()
        } else {
            "QR Data Exchange".to_owned()
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        event::listen_with(|event, _, id| match event {
            iced::Event::Window(window::Event::Closed) => Some(Message::WindowClosed(id)),
            iced::Event::Window(window::Event::FileHovered(_)) => Some(Message::FileHovered(id)),
            iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(id, path)),
            _ => None,
        })
    }

    fn fail(&mut self, message: &str) -> Task<Message> {
        self.status = Some(Err(message.to_owned()));
        Task::none()
    }

    /// Runs a slow function in the background while the controls are disabled.
    fn run<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
        done: impl Fn(T) -> Message + Send + 'static,
    ) -> Task<Message> {
        self.busy = true;
        self.status = None;
        Task::perform(
            async { tokio::task::spawn_blocking(work).await.expect("background task panicked") },
            done,
        )
    }

    fn load_files(&mut self, paths: Vec<PathBuf>) -> Task<Message> {
        if self.read_password.is_empty() {
            return self.fail("Please enter a password.");
        }
        let password = self.read_password.clone();
        self.run(move || load_files(&paths, &password), Message::PartsLoaded)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::TabSelected(tab) => {
                self.tab = tab;
                self.status = None;
            }
            Message::WindowOpened => {}
            Message::WindowClosed(id) => {
                if self.main_window == Some(id) {
                    return iced::exit();
                }
                if self.result_window == Some(id) {
                    self.result_window = None;
                    self.result.clear();
                }
            }
            Message::FileHovered(id) => self.new_drop = self.main_window == Some(id),
            Message::FileDropped(id, _) if self.main_window != Some(id) => {}
            Message::FileDropped(_, path) => {
                let first = std::mem::take(&mut self.new_drop);
                if self.tab == Tab::Read {
                    if self.busy {
                        self.waiting.push(path);
                    } else {
                        return self.load_files(vec![path]);
                    }
                } else if self.payload.is_none() && !self.busy {
                    if first {
                        self.selected.clear();
                    }
                    self.selected.push(path);
                }
            }

            Message::GeneratePassword(password) => self.generate_password = password,
            Message::RepeatPassword(password) => self.repeat_password = password,
            Message::BrowseFiles => {
                return Task::perform(AsyncFileDialog::new().pick_files(), |files| {
                    Message::InputSelected(files.map(to_paths))
                });
            }
            Message::BrowseFolder => {
                return Task::perform(AsyncFileDialog::new().pick_folder(), |folder| {
                    Message::InputSelected(folder.map(|f| vec![f.path().to_owned()]))
                });
            }
            Message::InputSelected(paths) => {
                if let Some(paths) = paths {
                    self.selected = paths;
                }
            }
            Message::Generate => {
                if self.generate_password.is_empty() {
                    return self.fail("Please enter a password.");
                }
                // There is no password recovery, so a typo would make the data unreadable.
                if self.generate_password != self.repeat_password {
                    return self.fail("The passwords do not match.");
                }
                if self.selected.is_empty() {
                    return self.fail("Please select file(s) or a folder.");
                }
                let paths = self.selected.clone();
                return self.run(
                    move || Payload::from_paths(&paths, MAX_QR_TEXT_LENGTH).map_err(|e| e.to_string()),
                    Message::Packed,
                );
            }
            Message::Packed(result) => {
                self.busy = false;
                match result {
                    Ok(payload) => {
                        let confirm = payload.many_parts_warning().is_some();
                        self.payload = Some(payload);
                        if !confirm {
                            return self.update(Message::Encrypt);
                        }
                    }
                    Err(e) => return self.fail(&e),
                }
            }
            Message::Encrypt => {
                if let Some(payload) = self.payload.take() {
                    let password = self.generate_password.clone();
                    return self.run(move || encrypt(&payload, &password), Message::Generated);
                }
            }
            Message::CancelGenerate => self.payload = None,
            Message::Generated(result) => {
                self.busy = false;
                match result {
                    Ok(parts) => {
                        self.result = parts;
                        self.current = 0;
                        self.result_status = None;
                        // A window that is still open shows the new QR codes.
                        if let Some(id) = self.result_window {
                            return window::gain_focus(id);
                        }
                        let (id, open) = window::open(window_settings(RESULT_SIZE));
                        self.result_window = Some(id);
                        return open.map(|_| Message::WindowOpened);
                    }
                    Err(e) => return self.fail(&e),
                }
            }

            Message::ShowPart(index) => self.current = index,
            Message::SaveCurrent if self.result.is_empty() => {}
            Message::SaveCurrent => {
                let text = self.result[self.current].text.clone();
                let name = format!("qr_part_{}_of_{}.png", self.current + 1, self.result.len());
                return Task::perform(
                    async move {
                        let file = AsyncFileDialog::new()
                            .set_file_name(name)
                            .add_filter("PNG files", &["png"])
                            .add_filter("SVG files", &["svg"])
                            .save_file()
                            .await?;
                        let mut path = file.path().to_owned();
                        if path.extension().is_none() {
                            path.set_extension("png");
                        }
                        Some(
                            service::save(&text, &path)
                                .map(|()| format!("QR code saved: {}", path.display()))
                                .map_err(|e| e.to_string()),
                        )
                    },
                    Message::Saved,
                );
            }
            Message::SaveAll => {
                let texts: Vec<String> = self.result.iter().map(|part| part.text.clone()).collect();
                return Task::perform(
                    async move {
                        let dialog = AsyncFileDialog::new().set_title("Select folder for QR codes");
                        let folder = dialog.pick_folder().await?;
                        Some(save_all(&texts, folder.path()))
                    },
                    Message::Saved,
                );
            }
            Message::Saved(outcome) => {
                if outcome.is_some() {
                    self.result_status = outcome;
                }
            }
            Message::CloseResult => {
                if let Some(id) = self.result_window {
                    return window::close(id);
                }
            }

            Message::ReadPassword(password) => self.read_password = password,
            Message::TextChanged(text) => self.text = text,
            Message::AddText => {
                let texts = multi_part::split_texts(&self.text);
                if texts.is_empty() || self.busy {
                    return Task::none();
                }
                if self.read_password.is_empty() {
                    return self.fail("Please enter a password.");
                }
                self.text.clear();
                let password = self.read_password.clone();
                return self.run(move || decrypt_parts(texts, &password), Message::PartsLoaded);
            }
            Message::AddFiles => {
                let dialog = AsyncFileDialog::new()
                    .add_filter(
                        "QR code files",
                        &["png", "jpg", "jpeg", "bmp", "gif", "webp", "tif", "tiff", "txt"],
                    )
                    .add_filter("All files", &["*"]);
                return Task::perform(dialog.pick_files(), |files| {
                    Message::PartFilesSelected(files.map(to_paths))
                });
            }
            Message::PartFilesSelected(Some(paths)) if self.busy => self.waiting.extend(paths),
            Message::PartFilesSelected(Some(paths)) => return self.load_files(paths),
            Message::PartFilesSelected(None) => {}
            Message::PartsLoaded((parts, mut errors)) => {
                self.busy = false;
                for part in parts {
                    if let Err(e) = self.parts.add(part.number, part.total, part.text) {
                        errors.push(e);
                    }
                }
                // Keep errors of a drop that is loaded in several rounds.
                if !errors.is_empty() {
                    self.status = Some(Err(errors.join("\n")));
                }
                if !self.waiting.is_empty() {
                    let previous = self.status.take();
                    let paths = std::mem::take(&mut self.waiting);
                    let task = self.load_files(paths);
                    self.status = previous.or(self.status.take());
                    return task;
                }
            }
            Message::ClearParts => {
                self.parts = Collector::default();
                self.status = None;
            }
            Message::Decrypt => {
                let dialog = AsyncFileDialog::new().set_title("Select output folder");
                return Task::perform(dialog.pick_folder(), |folder| {
                    Message::OutputSelected(folder.map(|f| f.path().to_owned()))
                });
            }
            Message::OutputSelected(Some(dir)) if !self.busy => {
                let (texts, password) = (self.parts.texts(), self.read_password.clone());
                return self.run(move || extract(&texts, &password, &dir), Message::Decrypted);
            }
            Message::OutputSelected(_) => {}
            Message::Decrypted(outcome) => {
                self.busy = false;
                self.status = Some(outcome);
            }
        }
        Task::none()
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if self.result_window == Some(id) {
            return self.result_view();
        }
        let mut content = column![].spacing(15).padding(15);
        if let Some(warning) = self.payload.as_ref().and_then(Payload::many_parts_warning) {
            content = content.push(text(warning)).push(
                row![
                    button("Continue").on_press(Message::Encrypt),
                    button("Cancel").style(button::secondary).on_press(Message::CancelGenerate),
                ]
                .spacing(10),
            );
        } else {
            let tab = |label, tab| {
                button(label)
                    .style(if self.tab == tab { button::primary } else { button::secondary })
                    .on_press_maybe(self.when_idle(Message::TabSelected(tab)))
            };
            content = content
                .push(row![tab("Generate QR", Tab::Generate), tab("Read QR", Tab::Read)].spacing(5))
                .push(match self.tab {
                    Tab::Generate => self.generate_view(),
                    Tab::Read => self.read_view(),
                });
        }

        if self.busy {
            content = content.push(text("Processing..."));
        }
        if let Some(status) = &self.status {
            content = content.push(status_view(status));
        }
        content.into()
    }

    fn when_idle(&self, message: Message) -> Option<Message> {
        (!self.busy).then_some(message)
    }

    fn generate_view(&self) -> Element<'_, Message> {
        let selection = match self.selected.as_slice() {
            [] => "(nothing selected)".to_owned(),
            [path] => path.display().to_string(),
            paths => format!("{} items selected", paths.len()),
        };
        column![
            labeled("Password:", password_input(&self.generate_password, Message::GeneratePassword)),
            labeled("Repeat password:", password_input(&self.repeat_password, Message::RepeatPassword)),
            labeled("Files/Folder:", text(selection).width(Length::Fill)),
            labeled(
                "",
                row![
                    button("Browse Files").on_press_maybe(self.when_idle(Message::BrowseFiles)),
                    button("Browse Folder").on_press_maybe(self.when_idle(Message::BrowseFolder)),
                ]
                .spacing(10)
            ),
            labeled("", text("...or drag & drop files/folders onto this window").style(text::secondary)),
            row![
                space::horizontal(),
                button("Generate QR").on_press_maybe(self.when_idle(Message::Generate)),
            ],
        ]
        .spacing(12)
        .into()
    }

    fn result_view(&self) -> Element<'_, Message> {
        let total = self.result.len();
        // Empty for a moment while the window is closing.
        let Some(part) = self.result.get(self.current) else {
            return text("").into();
        };
        let previous = self.current.checked_sub(1).map(Message::ShowPart);
        let next = (self.current + 1 < total).then_some(Message::ShowPart(self.current + 1));
        // The QR text is base64, so it can be cut at any byte.
        let preview = match part.text.get(..50) {
            Some(start) => format!("QR text: {start}..."),
            None => format!("QR text: {}", part.text),
        };
        let mut content = column![
            text(format!("{total} QR code(s) generated")).size(18),
            row![
                button("< Previous").on_press_maybe(previous),
                text(format!("Part {}/{total}", self.current + 1)),
                button("Next >").on_press_maybe(next),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            container(
                image(part.image.clone())
                    .content_fit(ContentFit::Contain)
                    .width(Length::Fill)
                    .height(Length::Fill)
            )
            .center(Length::Fill),
            text(preview).size(13),
            row![
                button("Save All").on_press(Message::SaveAll),
                button("Save Current").on_press(Message::SaveCurrent),
                button("Close").style(button::secondary).on_press(Message::CloseResult),
            ]
            .spacing(10),
        ]
        .spacing(10)
        .padding(15)
        .align_x(Alignment::Center);
        if let Some(status) = &self.result_status {
            content = content.push(status_view(status));
        }
        content.into()
    }

    fn read_view(&self) -> Element<'_, Message> {
        let ready = self.parts.is_complete() && !self.busy;
        column![
            labeled("Password:", password_input(&self.read_password, Message::ReadPassword)),
            labeled(
                "Text to add:",
                row![
                    text_input("", &self.text)
                        .on_input(Message::TextChanged)
                        .on_submit(Message::AddText),
                    button("Add").on_press_maybe(self.when_idle(Message::AddText)),
                ]
                .spacing(10)
            ),
            labeled(
                "Loaded parts:",
                row![
                    button("Add QR Code File(s)").on_press_maybe(self.when_idle(Message::AddFiles)),
                    text(self.parts.status()),
                    button("Clear List")
                        .style(button::secondary)
                        .on_press_maybe(self.when_idle(Message::ClearParts)),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
            ),
            labeled("", text("...or drag & drop QR image/text files onto this window").style(text::secondary)),
            row![
                space::horizontal(),
                button("Decrypt and Extract to Folder").on_press_maybe(ready.then_some(Message::Decrypt)),
            ],
        ]
        .spacing(12)
        .into()
    }
}

fn labeled<'a>(label: &'a str, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![text(label).width(140), content.into()]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

fn password_input(value: &str, on_input: fn(String) -> Message) -> Element<'_, Message> {
    text_input("", value).secure(true).on_input(on_input).width(280).into()
}

fn status_view(status: &Result<String, String>) -> Element<'_, Message> {
    let (message, style): (_, fn(&Theme) -> text::Style) = match status {
        Ok(message) => (message, text::success),
        Err(message) => (message, text::danger),
    };
    scrollable(text(message).style(style).width(Length::Fill)).into()
}

fn to_paths(files: Vec<rfd::FileHandle>) -> Vec<PathBuf> {
    files.iter().map(|file| file.path().to_owned()).collect()
}

fn encrypt(payload: &Payload, password: &str) -> Result<Vec<QrPart>, String> {
    payload
        .encrypt(password)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|text| {
            let qr = service::render(&text).map_err(|e| e.to_string())?;
            let (width, height) = qr.dimensions();
            let rgba: Vec<u8> = qr.iter().flat_map(|&luma| [luma, luma, luma, 255]).collect();
            Ok(QrPart { text, image: image::Handle::from_rgba(width, height, rgba) })
        })
        .collect()
}

fn save_all(texts: &[String], dir: &Path) -> Result<String, String> {
    let total = texts.len();
    for (i, text) in texts.iter().enumerate() {
        let path = dir.join(format!("qr_part_{}_of_{total}.png", i + 1));
        service::save(text, &path).map_err(|e| e.to_string())?;
        let path = path.with_extension("txt");
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(format!("{total} QR codes saved to: {}", dir.display()))
}

fn decrypt_parts(texts: Vec<String>, password: &str) -> LoadResult {
    let mut result = LoadResult::default();
    for text in texts {
        match multi_part::decrypt_part(&text, password) {
            Ok(part) => result.0.push(DecryptedPart { text, number: part.number, total: part.total }),
            Err(e) => result.1.push(e.to_string()),
        }
    }
    result
}

fn load_files(paths: &[PathBuf], password: &str) -> LoadResult {
    let mut result = LoadResult::default();
    for path in paths {
        let texts = if service::has_extension(path, "txt") {
            std::fs::read_to_string(path)
                .map(|content| multi_part::split_texts(&content))
                .map_err(|e| format!("{}: {e}", path.display()))
        } else {
            service::read(path)
                .map(|text| vec![text])
                .map_err(|e| format!("{}: {e}", path.display()))
        };
        match texts {
            Ok(texts) => {
                let (parts, errors) = decrypt_parts(texts, password);
                result.0.extend(parts);
                result.1.extend(errors.iter().map(|e| format!("{}: {e}", path.display())));
            }
            Err(e) => result.1.push(e),
        }
    }
    result
}

fn extract(texts: &[String], password: &str, dir: &Path) -> Result<String, String> {
    let files = service::decrypt_to_dir(texts, password, dir).map_err(|e| e.to_string())?;
    let mut message = format!("{} file(s) extracted to: {}", files.len(), dir.display());
    for file in files.iter().take(10) {
        message += &format!("\n{}", file.display());
    }
    if files.len() > 10 {
        message += &format!("\n... and {} more", files.len() - 10);
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "test";

    #[test]
    fn generated_parts_can_be_saved_loaded_and_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "content").unwrap();
        let mut app = App { tab: Tab::Read, read_password: PASSWORD.into(), ..App::default() };

        let payload = Payload::from_paths(&[file], MAX_QR_TEXT_LENGTH).unwrap();
        let texts: Vec<String> = encrypt(&payload, PASSWORD).unwrap().into_iter().map(|p| p.text).collect();
        save_all(&texts, dir.path()).unwrap();

        for name in ["qr_part_1_of_1.png", "qr_part_1_of_1.txt"] {
            let loaded = load_files(&[dir.path().join(name)], PASSWORD);
            let _ = app.update(Message::PartsLoaded(loaded));
            assert!(app.status.is_none() && app.parts.is_complete());
        }
        let out = dir.path().join("out");
        extract(&app.parts.texts(), PASSWORD, &out).unwrap();
        assert_eq!(std::fs::read_to_string(out.join("a.txt")).unwrap(), "content");

        let (parts, errors) = load_files(&[dir.path().join("qr_part_1_of_1.txt")], "wrong");
        assert!(parts.is_empty() && errors.len() == 1);
    }

    #[test]
    fn a_new_drop_replaces_the_selection() {
        let (mut app, _) = App::new();
        app.selected = vec!["old".into()];
        let (main, other) = (app.main_window.unwrap(), window::Id::unique());
        for message in [
            Message::FileHovered(main),
            Message::FileHovered(main),
            Message::FileDropped(main, "a".into()),
            Message::FileDropped(main, "b".into()),
            Message::FileDropped(other, "c".into()),
        ] {
            let _ = app.update(message);
        }
        assert_eq!(app.selected, [PathBuf::from("a"), PathBuf::from("b")]);
    }

    #[test]
    fn qr_codes_have_their_own_window() {
        let part = |text: &str| QrPart { text: text.into(), image: image::Handle::from_rgba(1, 1, vec![0; 4]) };
        let (mut app, _) = App::new();
        let _ = app.update(Message::Generated(Ok(vec![part("a"), part("b")])));
        let id = app.result_window.unwrap();
        assert_ne!(app.main_window, Some(id));

        // Further QR codes replace the ones in the open window.
        let _ = app.update(Message::ShowPart(1));
        let _ = app.update(Message::Generated(Ok(vec![part("c")])));
        assert_eq!((app.result_window, app.current, app.result.len()), (Some(id), 0, 1));

        let _ = app.update(Message::WindowClosed(id));
        assert!(app.result_window.is_none() && app.result.is_empty());
        let _ = app.update(Message::SaveCurrent);
    }

    #[test]
    fn window_icon_is_readable() {
        assert!(window_icon().is_some());
    }

    #[test]
    fn missing_input_is_reported() {
        let mut app = App::default();
        let _ = app.update(Message::Generate);
        assert!(matches!(app.status, Some(Err(_))) && !app.busy);

        app.generate_password = "a".into();
        app.repeat_password = "b".into();
        app.selected = vec!["file".into()];
        let _ = app.update(Message::Generate);
        assert!(matches!(&app.status, Some(Err(e)) if e.contains("match")) && !app.busy);
    }

    #[test]
    fn many_parts_have_to_be_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, (0..2000u32).flat_map(|i| i.wrapping_mul(i).to_le_bytes()).collect::<Vec<_>>()).unwrap();
        let payload = |size| Payload::from_paths(std::slice::from_ref(&file), size).unwrap();
        assert!(payload(160).total_parts() >= multi_part::MANY_PARTS);

        let mut app = App::default();
        let _ = app.update(Message::Packed(Ok(payload(160))));
        assert!(app.payload.is_some() && !app.busy);
        let _ = app.update(Message::CancelGenerate);
        assert!(app.payload.is_none() && !app.busy);

        let _ = app.update(Message::Packed(Ok(payload(MAX_QR_TEXT_LENGTH))));
        assert!(app.payload.is_none() && app.busy);
    }
}
