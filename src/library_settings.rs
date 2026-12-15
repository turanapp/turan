use crate::appearance::Palette;
use gpui::{Context, Entity, IntoElement, SharedString, Window, div, prelude::*, px, rgb};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};

use crate::{
    library::{Entry, Kind, Library},
    settings::{Settings, settings_card},
};

pub struct LibrarySettings {
    kind: Kind,
    library: Entity<Library>,
    title: Entity<InputState>,
    keyword: Entity<InputState>,
    value: Entity<InputState>,
    selected: Option<i64>,
    message: Option<String>,
}

impl LibrarySettings {
    pub fn new(kind: Kind, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
        let keyword = cx.new(|cx| InputState::new(window, cx).placeholder("Keyword (optional)"));
        let value = cx.new(|cx| {
            let input = InputState::new(window, cx);
            match kind {
                Kind::Link => input.placeholder("https://example.com/search?q={query}"),
                Kind::Snippet => input.multi_line(true).rows(4).placeholder("Snippet text"),
                Kind::Command => input.placeholder("code {path}"),
            }
        });
        Self {
            kind,
            library: Library::entity(cx),
            title,
            keyword,
            value,
            selected: None,
            message: None,
        }
    }

    fn edit(&mut self, entry: Option<&Entry>, window: &mut Window, cx: &mut Context<Settings>) {
        self.selected = entry.map(|entry| entry.id);
        self.message = None;
        for (input, text) in [
            (&self.title, entry.map(|entry| entry.title.as_str())),
            (&self.keyword, entry.map(|entry| entry.keyword.as_str())),
            (&self.value, entry.map(|entry| entry.value.as_str())),
        ] {
            input.update(cx, |input, cx| {
                input.set_value(
                    SharedString::from(text.unwrap_or("").to_owned()),
                    window,
                    cx,
                );
            });
        }
        self.title.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let title = self.title.read(cx).value();
        let keyword = self.keyword.read(cx).value();
        let value = self.value.read(cx).value();
        let result = self.library.update(cx, |library, cx| {
            library.save(self.selected, self.kind, &title, &keyword, &value)?;
            cx.notify();
            Ok::<_, String>(())
        });
        self.message = Some(match result {
            Ok(()) => {
                self.edit(None, window, cx);
                "Saved".into()
            }
            Err(error) => error,
        });
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(id) = self.selected else {
            return;
        };
        let result = self.library.update(cx, |library, cx| {
            library.delete(id)?;
            cx.notify();
            Ok::<_, String>(())
        });
        self.message = Some(match result {
            Ok(()) => {
                self.edit(None, window, cx);
                "Deleted".into()
            }
            Err(error) => error,
        });
        cx.notify();
    }

    pub fn render(&self, cx: &mut Context<Settings>) -> impl IntoElement {
        let kind = self.kind;
        let entries = self.library.read(cx).entries(kind);
        let palette = Palette::current(cx);
        div()
            .flex().flex_col().flex_1().min_h_0().gap(px(10.))
            .child(
                settings_card(palette)
                    .gap(px(7.))
                    .child(div().flex().items_center().justify_between()
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                            if self.selected.is_some() { "Edit entry" } else { "New entry" }
                        ))
                        .when(self.selected.is_some(), |row| row.child(
                            Button::new("new-library-entry").ghost().xsmall().label("New")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.library_editor(kind).edit(None, window, cx)
                                }))
                        )))
                    .child(div().flex().gap(px(8.))
                        .child(field(palette, "Name", &self.title))
                        .child(field(palette, "Keyword", &self.keyword)))
                    .child(field(
                        palette,
                        match kind {
                            Kind::Link => "URL",
                            Kind::Snippet => "Text",
                            Kind::Command => "Command",
                        },
                        &self.value,
                    ))
                    .when(kind != Kind::Snippet, |panel| {
                        panel.child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(
                            if kind == Kind::Command {
                                "Use {path} for an optional argument with file and folder suggestions."
                            } else {
                                "Use {query} to pass text entered after the keyword."
                            },
                        ))
                    })
                    .child(div().flex().items_center().gap(px(6.))
                        .child(Button::new("save-library-entry").primary().small().label("Save")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.library_editor(kind).save(window, cx)
                            })))
                        .when(self.selected.is_some(), |row| row.child(
                            Button::new("delete-library-entry").ghost().small().label("Delete")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.library_editor(kind).delete(window, cx)
                                }))
                        ))
                        .when_some(self.message.clone(), |row, message| {
                            row.child(div().min_w_0().text_size(px(11.)).child(message))
                        })),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().gap(px(5.))
                .child(div().px(px(2.)).text_size(px(11.)).text_color(rgb(palette.muted)).child("Saved entries"))
                .child(div().id("saved-library-entries").flex_1().min_h_0().overflow_y_scroll()
                    .border_1().rounded(px(12.)).border_color(palette.divider()).bg(palette.surface(palette.card))
                    .when(entries.is_empty(), |list| list.child(
                        div().px(px(10.)).py(px(7.)).text_size(px(11.)).text_color(rgb(palette.muted))
                            .child("No saved entries")
                    ))
                    .children(entries.into_iter().map(|entry| {
                        let selected = self.selected == Some(entry.id);
                        div().id(("library-entry", entry.id as u64))
                            .flex().items_center().justify_between().gap(px(8.))
                            .h(px(29.)).px(px(9.)).cursor_pointer().text_size(px(12.))
                            .when(selected, |row| row.bg(palette.surface(palette.selected)))
                            .when(!selected, |row| row.hover(|row| row.bg(palette.surface(palette.hover))))
                            .child(div().min_w_0().truncate().child(entry.title.clone()))
                            .when(!entry.keyword.is_empty(), |row| row.child(
                                div().max_w(px(126.)).truncate().px(px(5.)).rounded(px(3.))
                                    .bg(palette.surface(palette.raised)).text_size(px(10.)).text_color(rgb(palette.muted))
                                    .child(entry.keyword.clone())
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.library_editor(kind).edit(Some(&entry), window, cx)
                            }))
                    }))),
            )
    }
}

fn field(palette: Palette, label: &'static str, input: &Entity<InputState>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(palette.muted))
                .child(label),
        )
        .child(Input::new(input).small().text_size(px(12.)))
}
