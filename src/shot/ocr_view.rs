//! The OCR preview window: shows text recognized by `Windows.Media.Ocr` from a captured region, lets the user switch between
//! installed Windows OCR language packs, edit the recognized text, copy it to the clipboard, or save it as a UTF-8 `.txt` file.
//! Unlike the snip overlay, this is a normal focusable window so the user can select, edit and copy text naturally.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::{Glass, Poll};
use crate::look::{self, Look};
use crate::settings::{self, Settings};
use crate::snip::frame::Frame;
use crate::text;
use crate::win::ocr::{self, OcrLanguage, OcrWordBox};
use crate::win::pdf;

pub const WIDTH: f32 = 520.0;
pub const HEIGHT: f32 = 420.0;

pub struct OcrView {
    frame: Arc<Frame>,
    editor: Entity<EditorState>,
    words: Vec<OcrWordBox>,
    languages: Vec<OcrLanguage>,
    active_lang: String,
    status: Option<SharedString>,
    glass: Glass,
    glass_wanted: bool,
    glass_applied: bool,
    run_gen: u64,
    _subs: Vec<Subscription>,
}

impl OcrView {
    pub fn new(frame: Arc<Frame>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let look = look::current(cx);
        look::apply(&look, &look::current_rf(cx), window, cx);
        let hwnd = super::hwnd_of(window);
        let active_lang = cx.try_global::<Settings>().map(|s| s.ocr_language.clone()).unwrap_or_default();
        let editor = cx.new(|cx| EditorState::new(window, cx).soft_wrap(true).placeholder(text::ocr_running()));
        let mut subs = Vec::new();
        subs.push(cx.observe_global_in::<look::Current>(window, |this, window, cx| {
            this.sync_glass(window, cx);
            this.apply_look(window, cx);
        }));
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            this.sync_glass(window, cx);
            this.apply_look(window, cx);
        }));
        let me = cx.entity_id();
        cx.on_release(move |_, cx| {
            super::ocr_closed(me, cx);
        })
        .detach();

        let mut this = OcrView {
            frame,
            editor,
            words: Vec::new(),
            languages: Vec::new(),
            active_lang,
            status: Some(text::ocr_running().into()),
            glass: Glass::default(),
            glass_wanted: false,
            glass_applied: false,
            run_gen: 0,
            _subs: subs,
        };
        this.start_glass(hwnd, look.glass, look.palette.dark, window, cx);
        this.load_languages(cx);
        this.run_ocr(window, cx);
        this
    }

    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rf = look::current_rf(cx);
        let base = look::current(cx);
        let shown = self.glass.shown() && base.glass;
        if self.glass_applied && !shown {
            window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        }
        self.glass_applied = shown;
        let next = if shown { look::over_glass(base, rf.hg[4], rf.theme == look::rf_settings::ThemePref::Black) } else { base };
        look::apply(&next, &rf, window, cx);
        cx.notify();
    }

    fn painted_look(&self, cx: &App) -> Look {
        let base = look::current(cx);
        if self.glass_applied {
            let rf = look::current_rf(cx);
            look::over_glass(base, rf.hg[4], rf.theme == look::rf_settings::ThemePref::Black)
        } else {
            base
        }
    }

    fn sync_glass(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = look::current(cx);
        if look.glass == self.glass_wanted {
            return;
        }
        let hwnd = super::hwnd_of(window);
        self.glass.stop();
        self.start_glass(hwnd, look.glass, look.palette.dark, window, cx);
    }

    fn start_glass(&mut self, hwnd: isize, wanted: bool, dark: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.glass_wanted = wanted;
        if !wanted || !Glass::AVAILABLE {
            return;
        }
        if !self.glass.start(hwnd, dark) {
            log::warn!("HyperGlass did not start on the OCR window: {}", self.glass.failure().unwrap_or_default());
            return;
        }
        let generation = self.glass.generation();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(shown) = this.update(cx, |t, _| t.glass.shown()) else { break };
                cx.background_executor().timer(Duration::from_millis(if shown { 500 } else { 50 })).await;
                let Ok(go_on) = this.update_in(cx, |t, window, cx| match t.glass.poll(generation) {
                    Poll::Stop => false,
                    Poll::Starting => true,
                    Poll::Running { first } => {
                        if first {
                            t.apply_look(window, cx);
                        }
                        true
                    }
                    Poll::Failed => {
                        t.apply_look(window, cx);
                        false
                    }
                }) else {
                    break;
                };
                if !go_on {
                    break;
                }
            }
        })
        .detach();
    }

    fn load_languages(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let langs = cx.background_executor().spawn(async { ocr::available_languages() }).await;
            let _ = this.update(cx, |this, cx| {
                this.languages = langs;
                if this.languages.is_empty() && this.status.is_none() {
                    this.status = Some(text::ocr_no_languages().into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_ocr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_gen += 1;
        let run_gen = self.run_gen;
        self.status = Some(text::ocr_running().into());
        let frame = self.frame.clone();
        let lang = if self.active_lang.is_empty() { None } else { Some(self.active_lang.clone()) };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { ocr::recognize_bgra_full(&frame.bgra, frame.width, frame.height, lang.as_deref()) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.run_gen != run_gen {
                    return;
                }
                match res {
                    Ok(recognized) => {
                        let empty = recognized.text.trim().is_empty();
                        this.words = recognized.words;
                        this.editor.update(cx, |s, cx| s.set_value(recognized.text, window, cx));
                        this.status = empty.then(|| text::ocr_empty().into());
                    }
                    Err(e) => {
                        this.words.clear();
                        this.status = Some(e.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_lang(&mut self, tag: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_lang == tag {
            return;
        }
        self.active_lang = tag.clone();
        if cx.has_global::<Settings>() {
            settings::update(cx, |s| s.ocr_language = tag);
        }
        self.run_ocr(window, cx);
    }

    fn copy_text(&mut self, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        if value.is_empty() {
            self.status = Some(text::ocr_empty().into());
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { crate::snip::clip::write_text(&value) }).await;
            let _ = this.update(cx, |this, cx| {
                this.status = Some(match res {
                    Ok(()) => text::ocr_copied().into(),
                    Err(e) => e.into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn save_pdf(&mut self, cx: &mut Context<Self>) {
        let frame = self.frame.clone();
        let words = self.words.clone();
        let stem = format!("{}.pdf", text::snip_name());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let Some(path) = ocr::save_pdf_dialog(&stem)? else {
                        return Ok(None);
                    };
                    let bytes = pdf::build_searchable_pdf(&frame, &words)?;
                    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                    Ok::<Option<std::path::PathBuf>, String>(Some(path))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Some(path)) => this.status = Some(format!("{}: {}", text::ocr_saved(), path.display()).into()),
                    Ok(None) => {}
                    Err(e) => this.status = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_txt(&mut self, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        if value.is_empty() {
            self.status = Some(text::ocr_empty().into());
            cx.notify();
            return;
        }
        let stem = format!("{}.txt", text::snip_name());
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let Some(path) = ocr::save_text_dialog(&stem)? else {
                        return Ok(None);
                    };
                    std::fs::write(&path, value.as_bytes()).map_err(|e| e.to_string())?;
                    Ok::<Option<std::path::PathBuf>, String>(Some(path))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(Some(path)) => this.status = Some(format!("{}: {}", text::ocr_saved(), path.display()).into()),
                    Ok(None) => {}
                    Err(e) => this.status = Some(e.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn chip(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, look: &Look) -> Stateful<Div> {
    let p = &look.palette;
    let (hover, pressed) = (p.hover, p.pressed);
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(7.))
        .cursor_pointer()
        .when(on, |d| d.bg(p.accent).text_color(p.accent_text))
        .when(!on, |d| d.bg(p.tile_bg).hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)))
        .child(label.into())
}

impl Render for OcrView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.painted_look(cx);
        let p = look.palette;
        let is_default = self.active_lang.is_empty();

        let mut langs = h_flex().gap(px(6.)).flex_wrap().items_center().child(
            chip("ocr-lang-default", text::ocr_system_lang(), is_default, &look)
                .on_click(cx.listener(|this, _, window, cx| this.select_lang(String::new(), window, cx))),
        );
        for (i, lang) in self.languages.iter().enumerate() {
            let tag = lang.tag.clone();
            let active = self.active_lang == tag;
            let label: SharedString = lang.tag.clone().into();
            langs = langs.child(
                chip(("ocr-lang", i), label, active, &look)
                    .on_click(cx.listener(move |this, _, window, cx| this.select_lang(tag.clone(), window, cx))),
            );
        }

        v_flex()
            .id("ocr-view")
            .size_full()
            .bg(p.window_bg)
            .text_color(p.text)
            .text_sm()
            .child(
                TitleBar::new()
                    .bg(p.titlebar_bg)
                    .border_color(p.divider)
                    .child(div().px(px(12.)).font_weight(FontWeight::MEDIUM).child(text::ocr_title())),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(px(14.))
                    .gap(px(10.))
                    .bg(p.content_bg)
                    .child(langs)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(Editor::new(&self.editor).h_full()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.))
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(p.text_secondary)
                                    .children(self.status.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .child(
                                        chip("ocr-save-pdf", text::ocr_save_pdf(), false, &look)
                                            .on_click(cx.listener(|this, _, _, cx| this.save_pdf(cx))),
                                    )
                                    .child(
                                        chip("ocr-save", text::ocr_save_txt(), false, &look)
                                            .on_click(cx.listener(|this, _, _, cx| this.save_txt(cx))),
                                    )
                                    .child(
                                        chip("ocr-copy", text::ocr_copy(), true, &look)
                                            .on_click(cx.listener(|this, _, _, cx| this.copy_text(cx))),
                                    ),
                            ),
                    ),
            )
    }
}
