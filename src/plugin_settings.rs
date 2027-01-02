use crate::{
    appearance::Palette,
    command_icons::Symbol,
    plugin_install::{self as manager, Candidate, RegistryEntry, Repository, UpdateAvailability},
    plugins::{Plugin, Plugins},
};
use gpui::{
    Context, Entity, IntoElement, Render, Subscription, Task, Window, div, prelude::*, px, rgb,
};
use gpui_component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
    switch::Switch,
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Discover,
    Installed,
    Github,
}
#[derive(Clone)]
enum Review {
    Package(Box<Candidate>),
    Remove(Plugin),
    Rollback(Plugin),
}
enum Job {
    Catalog(
        Vec<RegistryEntry>,
        HashMap<String, Candidate>,
        HashMap<String, String>,
        Vec<String>,
    ),
    Checked(String, Option<(Candidate, UpdateAvailability)>),
    Candidate(Box<Candidate>),
    Changed(String, Option<String>),
}
pub struct PluginSettings {
    plugins: Entity<Plugins>,
    tab: Tab,
    repository: Entity<InputState>,
    catalog: Vec<RegistryEntry>,
    updates: HashMap<String, Candidate>,
    checked: HashMap<String, String>,
    github_target: Option<String>,
    checking_plugin: Option<String>,
    review: Option<Review>,
    busy: bool,
    initial: bool,
    task: Option<Task<()>>,
    _poll: Task<()>,
    message: Option<(String, bool)>,
    editor: Option<(String, Entity<crate::plugin_form::PluginForm>)>,
    scroll: gpui::ScrollHandle,
    _submit: Option<Subscription>,
    _updates: Subscription,
}
impl PluginSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let plugins = Plugins::entity(cx);
        let updates = cx.observe(&plugins, |_, _, cx| cx.notify());
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(6 * 60 * 60))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if !this.busy && this.review.is_none() {
                            this.refresh(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            plugins,
            tab: Tab::Discover,
            repository: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://github.com/owner/repository")
            }),
            catalog: Vec::new(),
            updates: HashMap::new(),
            checked: HashMap::new(),
            github_target: None,
            checking_plugin: None,
            review: None,
            busy: false,
            initial: true,
            task: None,
            _poll: poll,
            message: None,
            editor: None,
            scroll: Default::default(),
            _submit: None,
            _updates: updates,
        }
    }
    fn run(
        &mut self,
        work: impl FnOnce() -> Result<Job, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = None;
        let background = cx.background_spawn(async move { work() });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = background.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                let checking = this.checking_plugin.take();
                match result {
                    Ok(Job::Catalog(entries, updates, checked, errors)) => {
                        this.catalog = entries;
                        this.updates = updates;
                        this.checked = checked;
                        this.message = Some((
                            if errors.is_empty() {
                                "Plugin catalog and updates checked.".into()
                            } else {
                                errors.join("\n")
                            },
                            errors.is_empty(),
                        ));
                    }
                    Ok(Job::Checked(id, result)) => {
                        this.updates.remove(&id);
                        match result {
                            Some((candidate,status)) => {
                                this.checked.insert(id.clone(), update_status(&candidate,status));
                                if matches!(status,UpdateAvailability::Update|UpdateAvailability::Connect) { this.updates.insert(id,candidate); }
                                this.tab=Tab::Installed;
                            },
                            None => {
                                this.github_target=Some(id);
                                this.tab=Tab::Github;
                                this.message=Some(("Choose this plugin's GitHub repository to connect update checks. The release ID must match the installed plugin.".into(),true));
                            },
                        }
                    },
                    Ok(Job::Candidate(candidate)) => this.review = Some(Review::Package(candidate)),
                    Ok(Job::Changed(mut message, disable)) => {
                        let mut success = true;
                        this.plugins.update(cx, |plugins, cx| {
                            plugins.reload();
                            if let Some(id) = disable {
                                if let Err(error) = plugins.set_enabled(&id, false) {
                                    success = false;
                                    message
                                        .push_str(&format!(" Could not disable plugin: {error}"));
                                }
                            }
                            cx.notify();
                        });
                        this.updates.clear();
                        this.checked.clear();
                        this.github_target=None;
                        this.review = None;
                        this.editor = None;
                        this._submit = None;
                        this.tab = Tab::Installed;
                        this.message = Some((message, success));
                    }
                    Err(error) => {
                        if let Some(id)=checking { this.checked.insert(id,format!("Update check failed: {error}")); }
                        this.message = Some((error, false));
                    },
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let plugins = self.plugins.read(cx).entries();
        self.run(
            move || {
                let mut errors = Vec::new();
                let catalog = match manager::registry() {
                    Ok(entries) => entries,
                    Err(error) => {
                        errors.push(format!("Official registry unavailable: {error}"));
                        Vec::new()
                    }
                };
                let mut updates = HashMap::new();
                let mut checked = HashMap::new();
                for plugin in plugins {
                    match manager::check_update(&plugin, &catalog) {
                        Ok(Some((candidate, status))) => {
                            checked.insert(
                                plugin.manifest.id.clone(),
                                update_status(&candidate, status),
                            );
                            if matches!(
                                status,
                                UpdateAvailability::Update | UpdateAvailability::Connect
                            ) {
                                updates.insert(plugin.manifest.id, candidate);
                            }
                        }
                        Ok(None) => {
                            checked.insert(
                                plugin.manifest.id,
                                "Choose a GitHub repository to enable update checks.".into(),
                            );
                        }
                        Err(error) => {
                            checked.insert(
                                plugin.manifest.id,
                                format!("Update check failed: {error}"),
                            );
                            errors.push(format!("{}: {error}", plugin.manifest.name));
                        }
                    }
                }
                Ok(Job::Catalog(catalog, updates, checked, errors))
            },
            cx,
        );
    }
    fn check_plugin(&mut self, plugin: Plugin, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut catalog = self.catalog.clone();
        let id = plugin.manifest.id.clone();
        self.checking_plugin = Some(id.clone());
        self.checked
            .insert(id.clone(), "Checking for updates…".into());
        self.run(
            move || {
                if catalog.is_empty() && manager::receipt(&plugin.directory)?.is_none() {
                    catalog = manager::registry()?;
                }
                Ok(Job::Checked(id, manager::check_update(&plugin, &catalog)?))
            },
            cx,
        );
    }
    fn configure(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let collapse = self
            .editor
            .as_ref()
            .is_some_and(|(current, _)| *current == id);
        self.close_editor(window, cx);
        if collapse {
            return;
        }
        let Some(plugin) = self
            .plugins
            .read(cx)
            .entries()
            .into_iter()
            .find(|p| p.manifest.id == id)
        else {
            return;
        };
        let form = cx.new(|cx| {
            crate::plugin_form::PluginForm::new(
                plugin.manifest.preferences,
                plugin.preferences,
                "Save Settings".into(),
                window,
                cx,
            )
            .with_external_submit()
        });
        self._submit = Some(cx.subscribe_in(
            &form,
            window,
            |this, submitted, event: &crate::plugin_form::Submit, window, cx| {
                if this
                    .editor
                    .as_ref()
                    .is_none_or(|(_, form)| form != submitted)
                {
                    return;
                }
                let Some((id, _)) = &this.editor else {
                    return;
                };
                let id = id.clone();
                this.message = Some(this.plugins.update(cx, |plugins, cx| {
                    let result = plugins.save_preferences(&id, &event.0);
                    if result.is_ok() {
                        cx.notify();
                    }
                    match result {
                        Ok(()) => ("Settings saved".into(), true),
                        Err(error) => (error, false),
                    }
                }));
                if this.message.as_ref().is_some_and(|(_, ok)| *ok) {
                    if let Some((_, form)) = &this.editor {
                        form.update(cx, |form, cx| form.clear_secret_inputs(window, cx));
                    }
                }
                cx.notify();
            },
        ));
        self.editor = Some((id, form));
        self.message = None;
        // Reveal this card after its expanded content has been laid out.
        cx.on_next_frame(window, |this, _, cx| {
            if let Some((id, _)) = &this.editor {
                if let Some(index) = this
                    .plugins
                    .read(cx)
                    .entries()
                    .iter()
                    .position(|p| p.manifest.id == *id)
                {
                    // The Installed toolbar precedes the plugin cards.
                    this.scroll.scroll_to_top_of_item(index + 1);
                }
            }
            cx.notify();
        });
        cx.notify();
    }
    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._submit = None;
        if let Some((_, form)) = self.editor.take() {
            self.message = None;
            form.update(cx, |form, cx| form.clear_secret_inputs(window, cx));
        }
        cx.notify();
    }
    fn save_editor(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            if let Some((_, form)) = self.editor.clone() {
                let error = form.update(cx, |form, cx| {
                    form.submit(cx);
                    form.validation_error().map(str::to_owned)
                });
                if let Some(error) = error {
                    self.message = Some((error, false));
                }
                cx.notify();
            }
        }
    }
    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(review) = self.review.clone() else {
            return;
        };
        let plugins = self.plugins.read(cx).entries();
        match review {
            Review::Package(candidate) => {
                let existing = plugins
                    .into_iter()
                    .find(|p| p.manifest.id == candidate.manifest.id);
                let disable = existing.is_none().then(|| candidate.manifest.id.clone());
                self.run(
                    move || {
                        let root = crate::plugins::plugin_directory()
                            .map_err(|e| e.to_string())?
                            .canonicalize()
                            .map_err(|e| e.to_string())?;
                        manager::install(&root, &candidate, existing.as_ref())?;
                        Ok(Job::Changed(
                            if disable.is_some() {
                                "Plugin installed and disabled. Configure it before enabling."
                                    .into()
                            } else {
                                "Plugin updated. Settings and local data were retained.".into()
                            },
                            disable,
                        ))
                    },
                    cx,
                );
            }
            Review::Remove(plugin) => {
                let id = plugin.manifest.id.clone();
                if let Err(error) = self.plugins.update(cx, |plugins, cx| {
                    let result = plugins.set_enabled(&id, false);
                    cx.notify();
                    result
                }) {
                    self.message = Some((error, false));
                    return;
                }
                self.run(
                    move || {
                        let root=crate::plugins::plugin_directory().map_err(|e|e.to_string())?.canonicalize().map_err(|e|e.to_string())?;
                        let archive=manager::uninstall(&root,&plugin)?;
                        Ok(Job::Changed(
                            format!("Plugin removed. Settings and data were retained; package archived at {}.",archive.display()),
                            None,
                        ))
                    },
                    cx,
                );
            }
            Review::Rollback(plugin) => {
                let id = plugin.manifest.id.clone();
                self.run(
                    move || {
                        manager::rollback(&plugin)?;
                        Ok(Job::Changed(
                            "Previous package restored. Review its settings before enabling it."
                                .into(),
                            Some(id),
                        ))
                    },
                    cx,
                );
            }
        }
    }
}
impl Render for PluginSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.initial {
            self.initial = false;
            self.refresh(cx);
        }
        let palette = Palette::current(cx);
        let entries = self.plugins.read(cx).entries();
        let errors = self.plugins.read(cx).errors();
        let busy = self.busy;
        let active_editor = self
            .editor
            .clone()
            .filter(|_| self.tab == Tab::Installed && self.review.is_none());
        let editing = active_editor.is_some();
        div().size_full().min_h_0().flex().flex_col().gap(px(10.)).text_size(px(13.)).line_height(px(19.))
            .child(div().text_size(px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Plugins"))
            .child(div().flex().items_center().gap(px(8.)).children([(Tab::Discover,"Discover"),(Tab::Installed,"Installed"),(Tab::Github,"Add from GitHub")].into_iter().map(|(tab,label)|{
                button(palette,label,label).when(self.tab==tab,|button|button.bg(palette.surface(palette.selected))).on_click(cx.listener(move |this,_,window,cx|{if this.tab!=tab {this.close_editor(window,cx);}this.tab=tab;if !this.busy { this.review=None; if tab==Tab::Github { this.github_target=None; } }cx.notify();}))
            })).child(button(palette,"refresh","Check Updates").opacity(if busy{0.5}else{1.}).on_click(cx.listener(|this,_,_,cx|this.refresh(cx)))))
            .child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child("Plugins run local code with your account's access; declared permissions are informational, not a sandbox. Downloads never run installation scripts."))
            .child(div().id("plugin-settings-content").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col().gap(px(8.))
                .when(self.review.is_none() && self.tab==Tab::Discover,|panel|{
                    panel.child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(format!("Official registry · {}",manager::REGISTRY_URL)))
                        .when(self.catalog.is_empty(),|panel|panel.child("No catalog loaded. Check Updates to retry; GitHub installation remains available."))
                        .children(self.catalog.clone().into_iter().map(|entry|{
                            let installed=entries.iter().any(|p|p.manifest.id==entry.id);
                            card(palette).child(div().child(format!("{} · Official",entry.name))).child(div().text_size(px(12.)).text_color(rgb(palette.muted)).child(entry.description.clone()))
                                .child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(entry.repository.url()))
                                .child(button(palette,format!("install-{}",entry.id),if installed{"Manage"}else if entry.available{"Review Install"}else{"Not released yet"})
                                    .opacity(if (!installed && !entry.available) || busy{0.5}else{1.})
                                    .on_click(cx.listener(move |this,_,_,cx|{if this.busy{return;}if installed{this.tab=Tab::Installed;this.message=None;cx.notify();return;}if !entry.available{return;}let entry=entry.clone();this.run(move ||manager::resolve(entry.repository.clone(),Some(&entry)).map(|c|Job::Candidate(Box::new(c))),cx);})))
                        }))
                })
                .when(self.review.is_none() && self.tab==Tab::Github,|panel|panel
                    .child(self.github_target.as_ref().map(|id|format!("Connect update source · {id}")).unwrap_or_else(||"Install from a public GitHub repository".into()))
                    .child(Input::new(&self.repository).small().text_size(px(12.)))
                    .child(div().text_size(px(12.)).text_color(rgb(palette.muted)).child("Third-party plugins are supplied by their authors. You are responsible for trusting the repository and its releases. Review the source and access before installing."))
                    .child(button(palette,"review-github","Review Release").opacity(if busy{0.5}else{1.}).on_click(cx.listener(|this,_,_,cx|{
                        if this.busy{return;}let url=this.repository.read(cx).value().to_string();
                        let target=this.github_target.clone();
                        match Repository::try_from(url){Ok(repo)=>this.run(move ||{
                            let candidate=manager::resolve(repo,None)?;
                            if target.as_ref().is_some_and(|id|*id!=candidate.manifest.id){return Err("This repository's release ID does not match the selected plugin.".into());}
                            Ok(Job::Candidate(Box::new(candidate)))
                        },cx),Err(error)=>{this.message=Some((error,false));cx.notify();}}
                    }))))
                .when(self.review.is_none() && self.tab==Tab::Installed,|panel|panel
                    .child(div().flex().gap(px(8.)).child(button(palette,"open-plugins","Open Plugins Folder").on_click(cx.listener(|this,_,_,cx|{
                        this.message=crate::plugins::plugin_directory().and_then(|path|{std::fs::create_dir_all(&path)?;crate::applications::open_target(path,false)}).err().map(|e|(e.to_string(),false));cx.notify();
                    }))).child(button(palette,"reload-plugins","Reload Local Plugins").on_click(cx.listener(|this,_,window,cx|{if this.busy{return;}this.close_editor(window,cx);this.plugins.update(cx,|plugins,cx|{plugins.reload();cx.notify();});cx.notify();}))))
                    .when(entries.is_empty(),|panel|panel.child("No plugins installed. Discover official plugins or add a GitHub repository."))
                    .children(entries.iter().cloned().map(|plugin|{
                        let id=plugin.manifest.id.clone();let toggle_id=id.clone();let configure_id=id.clone();
                        let expanded = self.editor.as_ref().filter(|(current,_)| current==&id).map(|(_,form)|form.clone());
                        let record=manager::receipt(&plugin.directory).ok().flatten();
                        let source=record.as_ref().map(|r|r.repository.url()).unwrap_or_else(||"Local folder · no update source".into());
                        let candidate=self.updates.get(&id).cloned();let rollback=manager::has_backup(&plugin.directory);
                        let remove=plugin.clone();let previous=plugin.clone();let check=plugin.clone();
                        card(palette)
                            .child(div().flex().items_center().justify_between().gap(px(8.)).child(format!("{} · {}",plugin.manifest.name,plugin.manifest.version))
                                .child(Switch::new(gpui::SharedString::from(format!("enable-{id}"))).small().checked(plugin.enabled).on_click(cx.listener(move |this,enabled:&bool,_,cx|{if this.busy{return;}this.message=this.plugins.update(cx,|plugins,cx|{let result=plugins.set_enabled(&toggle_id,*enabled);if result.is_ok(){cx.notify();}result.err().map(|e|(e,false))});cx.notify();}))))
                            .child(div().text_size(px(12.)).text_color(rgb(palette.muted)).child(plugin.manifest.description))
                            .child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(source))
                            .when_some(self.checked.get(&id).cloned(),|card,status|card.child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(status)))
                            .child(div().flex().flex_wrap().gap(px(8.))
                                .child(button(palette,format!("check-{id}"),"Check Updates").opacity(if busy{0.5}else{1.}).on_click(cx.listener(move |this,_,_,cx|this.check_plugin(check.clone(),cx))))
                                .when(!plugin.manifest.preferences.is_empty(),|row|row.child(button(palette,format!("configure-{id}"),"Configure").flex().items_center().gap(px(5.)).when(expanded.is_some(),|button|button.bg(palette.surface(palette.selected))).child(if expanded.is_some(){Symbol::ChevronDown}else{Symbol::ChevronRight}.glyph(12.,cx.theme().is_dark())).on_click(cx.listener(move |this,_,window,cx|this.configure(configure_id.clone(),window,cx)))))
                                .when_some(candidate,|row,candidate|row.child(button(palette,format!("update-{id}"),if record.is_none() {"Review & Connect"}else{"Review Update"}).on_click(cx.listener(move |this,_,_,cx|{if !this.busy{this.review=Some(Review::Package(Box::new(candidate.clone())));this.message=None;cx.notify();}}))))
                                .when(rollback,|row|row.child(button(palette,format!("rollback-{id}"),"Previous Version").on_click(cx.listener(move |this,_,_,cx|{if !this.busy{this.review=Some(Review::Rollback(previous.clone()));cx.notify();}}))))
                                .child(button(palette,format!("remove-{id}"),"Remove").on_click(cx.listener(move |this,_,_,cx|{if !this.busy{this.review=Some(Review::Remove(remove.clone()));cx.notify();}}))))
                            .when_some(expanded,|card,form|card.child(div().mt(px(5.)).pt(px(10.)).border_t_1().border_color(palette.divider()).child(form)))
                    }))
                    .children(errors.into_iter().map(|error|div().text_size(px(12.)).text_color(rgb(palette.error)).child(error))))
                .when_some(self.review.clone(),|panel,review|{
                    let (title,description,source,permissions,notes)=match review{
                        Review::Package(candidate)=>{
                            let old=entries.iter().find(|p|p.manifest.id==candidate.manifest.id);
                            let added=candidate.manifest.permissions.iter().filter(|permission|!old.is_some_and(|p|p.manifest.permissions.contains(permission))).cloned().collect::<Vec<_>>();
                            (format!("Review · {} {}",candidate.manifest.name,candidate.manifest.version),if candidate.official{"Official registry release".to_owned()}else{"Third-party release · install only if you trust this author".to_owned()},candidate.repository.url(),format!("Declared access: {}\nNew access: {}\nActual access: native code with your account's full access.",if candidate.manifest.permissions.is_empty(){"Not declared".into()}else{candidate.manifest.permissions.join(", ")},if added.is_empty(){"None declared".into()}else{added.join(", ")}),candidate.notes)
                        },
                        Review::Remove(plugin)=>(format!("Remove {}?",plugin.manifest.name),"Local data, settings and credentials will be retained. The plugin folder will be archived so removal can be recovered.".into(),String::new(),String::new(),String::new()),
                        Review::Rollback(plugin)=>(format!("Restore previous {} package?",plugin.manifest.name),"The previous installed package will be restored and disabled for review. Current local data is retained; data schema compatibility depends on the plugin.".into(),String::new(),String::new(),String::new()),
                    };
                    panel.child(card(palette).child(title).child(div().text_size(px(12.)).child(description)).child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(source)).child(div().text_size(px(12.)).child(permissions)).when(!notes.is_empty(),|panel|panel.child(div().text_size(px(12.)).child(notes)))
                        .child(div().flex().gap(px(8.)).child(button(palette,"confirm-plugin","Confirm").opacity(if busy{0.5}else{1.}).on_click(cx.listener(|this,_,_,cx|this.confirm(cx)))).child(button(palette,"cancel-plugin","Cancel").on_click(cx.listener(|this,_,_,cx|{if !this.busy{this.review=None;cx.notify();}})))))
                })
                .when(busy,|panel|panel.child(div().text_size(px(12.)).text_color(rgb(palette.muted)).child("Working…")))
                .when(!editing,|panel|panel.when_some(self.message.clone(),|panel,(message,success)|panel.child(div().text_size(px(12.)).text_color(rgb(if success{palette.success}else{palette.error})).child(message)))))
            .when_some(active_editor,|panel,(id,_)| {
                let name=entries.iter().find(|p|p.manifest.id==id).map(|p|p.manifest.name.clone()).unwrap_or(id);
                panel.child(div().id("plugin-configure-actions").flex_shrink_0().flex().items_center().justify_between().gap(px(12.)).pt(px(10.)).border_t_1().border_color(palette.divider())
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(div().text_size(px(12.)).child(format!("{name} settings")))
                        .when_some(self.message.clone(),|panel,(message,success)|panel.child(div().id("plugin-configure-status").max_h(px(60.)).overflow_y_scroll().text_size(px(11.)).text_color(rgb(if success{palette.success}else{palette.error})).child(message))))
                    .child(div().flex_shrink_0().flex().items_center().gap(px(8.))
                        .child(Button::new("close-plugin-configure").small().label("Close").on_click(cx.listener(|this,_,window,cx|this.close_editor(window,cx))))
                        .child(Button::new("save-plugin-configure").small().primary().label("Save").disabled(busy).on_click(cx.listener(|this,_,_,cx|this.save_editor(cx))))))
            })
    }
}
fn card(palette: Palette) -> gpui::Div {
    div()
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(palette.divider())
        .bg(palette.surface(palette.card))
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(5.))
}
fn button(
    palette: Palette,
    id: impl Into<gpui::SharedString>,
    title: &'static str,
) -> gpui::Stateful<gpui::Div> {
    // Dynamic IDs use SharedString at callers through ElementId conversion below.
    div()
        .id(id.into())
        .px(px(11.))
        .py(px(5.))
        .text_size(px(12.))
        .rounded(px(6.))
        .bg(palette.surface(palette.button))
        .cursor_pointer()
        .hover(|button| button.bg(palette.surface(palette.button_hover)))
        .child(title)
}

fn update_status(candidate: &Candidate, status: UpdateAvailability) -> String {
    match status {
        UpdateAvailability::Update => format!("Update available · {}", candidate.manifest.version),
        UpdateAvailability::Connect => format!(
            "Latest release: {} · connect this local installation for future updates",
            candidate.manifest.version
        ),
        UpdateAvailability::Current => format!("Up to date · {}", candidate.manifest.version),
        UpdateAvailability::Ahead => format!(
            "Installed version is newer than the latest release ({})",
            candidate.manifest.version
        ),
    }
}
