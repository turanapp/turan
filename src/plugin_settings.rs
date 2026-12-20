use crate::{appearance::Palette, plugins::Plugins};
use gpui::{Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px, rgb};
use gpui_component::{Sizable, switch::Switch};

pub struct PluginSettings {
    plugins: Entity<Plugins>,
    message: Option<(String, bool)>,
    editor: Option<(String, Entity<crate::plugin_form::PluginForm>)>,
    _submit: Option<Subscription>,
    _updates: Subscription,
}

impl PluginSettings {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let plugins = Plugins::entity(cx);
        let updates = cx.observe(&plugins, |_, _, cx| cx.notify());
        Self {
            plugins,
            message: None,
            editor: None,
            _submit: None,
            _updates: updates,
        }
    }
}

impl Render for PluginSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let entries = self.plugins.read(cx).entries();
        let errors = self.plugins.read(cx).errors();
        div().size_full().min_h_0().flex().flex_col().gap(px(10.))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Plugins"))
            .child(div().text_size(px(12.)).text_color(rgb(palette.muted))
                .child("Install a plugin folder, reload, then enable it here. Plugins run local code with your user account's access. Only enable plugins you trust."))
            .child(div().flex().gap(px(8.))
                .child(button(palette, "open-plugins", "Open Plugins Folder").on_click(cx.listener(|this, _, _, cx| {
                    this.message = crate::plugins::plugin_directory().and_then(|path| {
                        std::fs::create_dir_all(&path)?;
                        crate::applications::open_target(path, false)
                    }).err().map(|error| (error.to_string(), false));
                    cx.notify();
                })))
                .child(button(palette, "reload-plugins", "Reload Plugins").on_click(cx.listener(|this, _, _, cx| {
                    this.plugins.update(cx, |plugins, cx| { plugins.reload(); cx.notify(); });
                    this.message = None;
                    this.editor = None; this._submit = None;
                    cx.notify();
                }))))
            .child(div().id("installed-plugins").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.))
                .when(entries.is_empty(), |panel| panel.child("No plugins installed. Open the plugins folder and add your first plugin."))
                .children(entries.into_iter().map(|plugin| {
                    let id = plugin.manifest.id.clone();
                    let configure_id = id.clone();
                    let configurable = !plugin.manifest.preferences.is_empty();
                    div().p(px(12.)).rounded(px(10.)).border_1().border_color(palette.divider()).bg(palette.surface(palette.card))
                        .flex().flex_col().gap(px(5.))
                        .child(div().flex().items_center().justify_between().gap(px(8.))
                            .child(format!("{} · {}", plugin.manifest.name, plugin.manifest.version))
                            .child(Switch::new(gpui::SharedString::from(format!("enable-plugin-{id}"))).small().checked(plugin.enabled)
                                .on_click(cx.listener(move |this, enabled: &bool, _, cx| {
                                    this.message = this.plugins.update(cx, |plugins, cx| {
                                        let result = plugins.set_enabled(&id, *enabled);
                                        if result.is_ok() { cx.notify(); }
                                        result.err().map(|message|(message,false))
                                    });
                                    cx.notify();
                                }))))
                        .child(div().text_size(px(12.)).text_color(rgb(palette.muted)).child(plugin.manifest.description))
                        .child(div().text_size(px(11.)).text_color(rgb(palette.muted))
                            .child(format!("Keywords: {}", plugin.manifest.commands.iter().map(|command| command.keyword.as_str()).collect::<Vec<_>>().join(", "))))
                        .when(configurable, |card| card.child(button(palette, gpui::SharedString::from(format!("configure-{configure_id}")), "Configure")
                            .on_click(cx.listener(move |this,_,window,cx| {
                                let Some(plugin) = this.plugins.read(cx).entries().into_iter().find(|p|p.manifest.id == configure_id) else { return; };
                                let form = cx.new(|cx|crate::plugin_form::PluginForm::new(plugin.manifest.preferences,plugin.preferences,"Save Settings".into(),window,cx));
                                this._submit = Some(cx.subscribe_in(&form,window,|this,_,event: &crate::plugin_form::Submit,window,cx| {
                                    let Some((id,_)) = &this.editor else { return; }; let id = id.clone();
                                    this.message = Some(this.plugins.update(cx,|plugins,cx| {
                                        let result = plugins.save_preferences(&id,&event.0);
                                        if result.is_ok() { cx.notify(); }
                                        match result { Ok(()) => ("Settings saved".into(),true), Err(error) => (error,false) }
                                    }));
                                    if this.message.as_ref().is_some_and(|(_,success)|*success) {
                                        if let Some((_,form))=&this.editor { form.update(cx,|form,cx|form.clear_secret_inputs(window,cx)); }
                                    }
                                    cx.notify();
                                }));
                                this.editor = Some((configure_id.clone(),form)); this.message = None; cx.notify();
                            }))))
                }))
                .when_some(self.editor.clone(), |panel,(id,form)| panel.child(div().p(px(12.)).flex().flex_col().gap(px(8.)).child(format!("Settings · {id}")).child(form)))
                .children(errors.into_iter().map(|error| div().text_size(px(12.)).text_color(rgb(palette.error)).child(error)))
                .when_some(self.message.clone(), |panel,(message,success)| panel.child(div().text_size(px(12.)).text_color(rgb(if success {palette.success} else {palette.error})).child(message))))
    }
}

fn button(
    palette: Palette,
    id: impl Into<gpui::ElementId>,
    title: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(11.))
        .py(px(5.))
        .text_size(px(12.))
        .rounded(px(6.))
        .bg(palette.surface(palette.button))
        .cursor_pointer()
        .hover(|button| button.bg(palette.surface(palette.button_hover)))
        .child(title)
}
