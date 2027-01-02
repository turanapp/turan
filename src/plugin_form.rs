use crate::appearance::Palette;
use gpui::{
    Context, Entity, EventEmitter, IntoElement, Render, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
    switch::Switch,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    Textarea,
    Secret,
    Password,
    Number,
    Boolean,
    Select,
}

pub use crate::ui::select::SelectOption as Choice;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret_scope: Vec<String>,
    #[serde(default)]
    pub unlock_only: bool,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub choices: Vec<Choice>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Field {
    fn initial(&self) -> Value {
        if !self.default.is_null() {
            return self.default.clone();
        }
        match self.kind {
            FieldType::Text | FieldType::Textarea | FieldType::Password | FieldType::Secret => {
                Value::String(String::new())
            }
            FieldType::Number => serde_json::json!(self.min.unwrap_or(0.)),
            FieldType::Boolean => Value::Bool(false),
            FieldType::Select => Value::String(
                self.choices
                    .first()
                    .map(|c| c.value.clone())
                    .unwrap_or_default(),
            ),
        }
    }

    fn validate(&self, value: &Value, enforce_required: bool) -> Result<(), String> {
        let valid = match self.kind {
            FieldType::Secret => {
                value.is_null()
                    || value
                        .as_str()
                        .is_some_and(|s| s.len() <= 4096 && !s.contains(['\r', '\n', '\0']))
            }
            FieldType::Text | FieldType::Textarea | FieldType::Password => {
                value.as_str().is_some_and(|s| {
                    s.len() <= 16384
                        && (!enforce_required || !self.required || !s.trim().is_empty())
                })
            }
            FieldType::Number => value.as_f64().is_some_and(|n| {
                n.is_finite() && self.min.is_none_or(|m| n >= m) && self.max.is_none_or(|m| n <= m)
            }),
            FieldType::Boolean => value.is_boolean(),
            FieldType::Select => value
                .as_str()
                .is_some_and(|s| self.choices.iter().any(|c| c.value == s)),
        };
        if valid {
            Ok(())
        } else {
            Err(format!("Enter a valid value for {}.", self.label))
        }
    }
}

pub fn validate_fields(fields: &[Field]) -> Result<(), String> {
    if fields.len() > 32 {
        return Err("Use at most 32 fields.".into());
    }
    let mut ids = HashSet::new();
    for field in fields {
        if !crate::plugins::identifier(&field.id)
            || !ids.insert(&field.id)
            || field.label.trim().is_empty()
            || field.label.len() > 200
            || field.min.is_some_and(|m| !m.is_finite())
            || field.max.is_some_and(|m| !m.is_finite())
            || matches!((field.min, field.max), (Some(min), Some(max)) if min > max)
        {
            return Err("Fields need unique ids, short labels, and valid numeric bounds.".into());
        }
        if field.unlock_only && !matches!(field.kind, FieldType::Secret) {
            return Err("Only secret preferences can be unlock-only.".into());
        }
        if !field.secret_scope.is_empty() {
            let mut scope_ids = HashSet::new();
            if !matches!(field.kind, FieldType::Secret)
                || field.secret_scope.len() > 8
                || field.secret_scope.iter().any(|id| {
                    !scope_ids.insert(id)
                        || !fields.iter().any(|f| {
                            &f.id == id && matches!(f.kind, FieldType::Text | FieldType::Select)
                        })
                })
            {
                return Err(
                    "Secret scope must reference 1–8 distinct text/select preferences.".into(),
                );
            }
        }
        if matches!(field.kind, FieldType::Select) {
            let mut values = HashSet::new();
            if field.choices.is_empty()
                || field.choices.len() > 32
                || field.choices.iter().any(|c| {
                    c.label.trim().is_empty()
                        || c.label.len() > 200
                        || c.value.len() > 200
                        || !values.insert(&c.value)
                })
            {
                return Err("Select fields need 1–32 unique choices with labels.".into());
            }
        } else if !field.choices.is_empty() {
            return Err("Only select fields have choices.".into());
        }
        if matches!(field.kind, FieldType::Secret | FieldType::Password)
            && !field.default.is_null()
            && field.default != Value::String(String::new())
        {
            return Err("Secret fields cannot have nonempty defaults.".into());
        }
        field.validate(&field.initial(), false)?;
    }
    Ok(())
}

pub fn values(
    fields: &[Field],
    supplied: &Map<String, Value>,
    required: bool,
) -> Result<Map<String, Value>, String> {
    let mut values = Map::new();
    for field in fields {
        let value = supplied
            .get(&field.id)
            .cloned()
            .unwrap_or_else(|| field.initial());
        field.validate(&value, required)?;
        values.insert(field.id.clone(), value);
    }
    Ok(values)
}

pub struct Edited;
pub struct Submit(pub Map<String, Value>);
pub struct PluginForm {
    fields: Vec<Field>,
    values: Map<String, Value>,
    inputs: Vec<(String, Entity<InputState>)>,
    selects: Vec<(String, Entity<crate::ui::select::GlassSelect>)>,
    label: String,
    compact: bool,
    external_submit: bool,
    error: Option<String>,
    cleared_secrets: HashSet<String>,
    _subscriptions: Vec<Subscription>,
    input_subscriptions: HashMap<String, Subscription>,
}
impl EventEmitter<Submit> for PluginForm {}
impl EventEmitter<Edited> for PluginForm {}
impl PluginForm {
    pub fn new(
        fields: Vec<Field>,
        initial: Map<String, Value>,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let values = values(&fields, &initial, false).unwrap_or_default();
        let mut subscriptions = Vec::new();
        let mut input_subscriptions = HashMap::new();
        let inputs = fields
            .iter()
            .filter(|f| {
                matches!(
                    f.kind,
                    FieldType::Text | FieldType::Textarea | FieldType::Password | FieldType::Secret | FieldType::Number
                )
            })
            .map(|f| {
                let value = values
                    .get(&f.id)
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string())
                    })
                    .unwrap_or_default();
                let multiline = matches!(f.kind, FieldType::Textarea);
                let input = cx.new(|cx| {
                    let state = InputState::new(window, cx)
                        .default_value(value)
                        .masked(matches!(f.kind, FieldType::Secret | FieldType::Password));
                    if multiline {
                        state.multi_line(true).rows(4)
                    } else {
                        state
                    }
                });
                input_subscriptions.insert(f.id.clone(), cx.subscribe(&input, move |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary } if *secondary == multiline) {
                        this.submit(cx);
                    }
                }));
                (f.id.clone(), input)
            })
            .collect();
        let selects = fields
            .iter()
            .filter(|field| matches!(field.kind, FieldType::Select))
            .map(|field| {
                let value = values
                    .get(&field.id)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let select = cx.new(|cx| {
                    crate::ui::select::GlassSelect::new(field.choices.clone(), value, window, cx)
                });
                subscriptions.push(
                    cx.subscribe(&select, |_, _, _: &crate::ui::select::Changed, cx| {
                        cx.emit(Edited)
                    }),
                );
                (field.id.clone(), select)
            })
            .collect();
        Self {
            fields,
            values,
            inputs,
            selects,
            label,
            compact: false,
            external_submit: false,
            error: None,
            cleared_secrets: HashSet::new(),
            _subscriptions: subscriptions,
            input_subscriptions,
        }
    }
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
    /// Settings embed fields in an accordion and keep their actions outside the scroll area.
    pub fn with_external_submit(mut self) -> Self {
        self.external_submit = true;
        self
    }
    pub fn validation_error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn has_open_select(&self, cx: &gpui::App) -> bool {
        self.selects
            .iter()
            .any(|(_, select)| select.read(cx).is_open())
    }
    pub fn current_values(&self, cx: &gpui::App) -> Map<String, Value> {
        let mut values = self.values.clone();
        for (id, select) in &self.selects {
            values.insert(id.clone(), Value::String(select.read(cx).value().into()));
        }
        values
    }
    pub fn clear_secret_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, input) in &mut self.inputs {
            if self.fields.iter().any(|field| {
                field.id == *id && matches!(field.kind, FieldType::Secret | FieldType::Password)
            }) {
                // set_value ignores history but does not erase undo/redo. A
                // fresh entity makes previous secret edits unreachable by Undo.
                let replacement = cx.new(|cx| InputState::new(window, cx).masked(true));
                let subscription = cx.subscribe(&replacement, |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary: false }) {
                        this.submit(cx);
                    }
                });
                self.input_subscriptions.insert(id.clone(), subscription);
                *input = replacement;
                self.values.remove(id);
            }
        }
        self.cleared_secrets.clear();
    }
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        for (id, input) in &self.inputs {
            let text = input.read(cx).value();
            let field = self.fields.iter().find(|f| &f.id == id).unwrap();
            let value = match field.kind {
                FieldType::Number => text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or(Value::Null),
                FieldType::Secret if text.is_empty() && self.cleared_secrets.contains(id) => {
                    Value::Null
                }
                _ => Value::String(text.to_string()),
            };
            self.values.insert(id.clone(), value);
        }
        for (id, select) in &self.selects {
            self.values.insert(
                id.clone(),
                Value::String(select.read(cx).value().to_owned()),
            );
        }
        match values(&self.fields, &self.values, true) {
            Ok(values) => {
                self.error = None;
                cx.emit(Submit(values));
            }
            Err(error) => self.error = Some(error),
        }
        cx.notify();
    }
}
impl Render for PluginForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        div()
            .flex()
            .text_size(px(12.))
            .line_height(px(18.))
            .when(self.external_submit, |form| {
                form.w_full().min_w_0().flex_shrink_0()
            })
            .when(!self.compact, |form| form.flex_col())
            .when(self.compact, |form| {
                form.flex_row().justify_end().items_center().min_h(px(30.))
            })
            .gap(px(8.))
            .children(self.fields.iter().enumerate().map(|(index, field)| {
                let control = match field.kind {
                    FieldType::Text
                    | FieldType::Textarea
                    | FieldType::Secret
                    | FieldType::Password
                    | FieldType::Number => {
                        let input = Input::new(
                            &self
                                .inputs
                                .iter()
                                .find(|(id, _)| id == &field.id)
                                .unwrap()
                                .1,
                        )
                        .small();
                        div()
                            .w_full()
                            .when(
                                matches!(field.kind, FieldType::Password | FieldType::Secret),
                                |container| {
                                    container
                                        .capture_action(
                                            |_: &gpui_component::input::Copy, window, cx| {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                            },
                                        )
                                        .capture_action(
                                            |_: &gpui_component::input::Cut, window, cx| {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                            },
                                        )
                                },
                            )
                            .child(input)
                            .into_any_element()
                    }
                    FieldType::Boolean => {
                        let id = field.id.clone();
                        Switch::new(("plugin-field", index))
                            .checked(
                                self.values
                                    .get(&id)
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false),
                            )
                            .on_click(cx.listener(move |this, value: &bool, _, cx| {
                                this.values.insert(id.clone(), Value::Bool(*value));
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                    FieldType::Select => self
                        .selects
                        .iter()
                        .find(|(id, _)| id == &field.id)
                        .unwrap()
                        .1
                        .clone()
                        .into_any_element(),
                };
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .when(self.compact, |field| field.w(px(118.)))
                    .gap(px(4.))
                    .when(!self.compact, |row| {
                        row.child(
                            div()
                                .text_size(px(11.))
                                .text_color(gpui::rgb(palette.muted))
                                .child(format!(
                                    "{}{}",
                                    field.label,
                                    if field.required { " *" } else { "" }
                                )),
                        )
                    })
                    .child(control)
                    .when(matches!(field.kind, FieldType::Secret), |row| {
                        let id = field.id.clone();
                        row.child(
                            div().text_size(px(11.)).child(
                                "Leave blank to keep the saved key. Stored in macOS Keychain.",
                            ),
                        )
                        .child(
                            div()
                                .id(("clear-plugin-secret", index))
                                .cursor_pointer()
                                .child("Remove saved key")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.cleared_secrets.insert(id.clone());
                                    if let Some((_, input)) =
                                        this.inputs.iter().find(|(key, _)| key == &id)
                                    {
                                        input.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                    }
                                    cx.notify();
                                })),
                        )
                    })
            }))
            .when_some(self.error.clone(), |panel, error| {
                panel.child(div().text_color(gpui::rgb(palette.error)).child(error))
            })
            .when(!self.external_submit, |form| {
                form.child(
                    div()
                        .id("submit-plugin-form")
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(10.))
                        .py(px(if self.compact { 3. } else { 6. }))
                        .rounded(px(6.))
                        .text_size(px(if self.compact { 11. } else { 12. }))
                        .when(!self.compact, |button| {
                            button.bg(palette.surface(palette.button))
                        })
                        .hover(|button| button.bg(palette.surface(palette.hover)))
                        .cursor_pointer()
                        .child(if self.compact {
                            format!("{} ↵", self.label)
                        } else {
                            self.label.clone()
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn fields() -> Vec<Field> {
        serde_json::from_value(json!([
            {"id":"name","label":"Name","type":"text","required":true},
            {"id":"count","label":"Count","type":"number","min":1,"max":3,"default":2},
            {"id":"enabled","label":"Enabled","type":"boolean"},
            {"id":"style","label":"Style","type":"select","choices":[{"label":"Short","value":"short"},{"label":"Long","value":"long"}]}
        ])).unwrap()
    }
    #[test]
    fn validates_form_values_and_materializes_typed_defaults() {
        let schema = fields();
        validate_fields(&schema).unwrap();
        let defaults = values(&schema, &Map::new(), false).unwrap();
        assert_eq!(defaults["count"], json!(2));
        assert_eq!(defaults["enabled"], json!(false));
        assert_eq!(defaults["style"], json!("short"));
        assert!(values(&schema, &defaults, true).is_err());
        let mut input = defaults;
        input.insert("name".into(), json!("Ada"));
        assert!(values(&schema, &input, true).is_ok());
        for (key, bad) in [
            ("count", json!(4)),
            ("count", json!("2")),
            ("enabled", json!("true")),
            ("style", json!("missing")),
            ("name", json!("   ")),
        ] {
            let mut invalid = input.clone();
            invalid.insert(key.into(), bad);
            assert!(values(&schema, &invalid, true).is_err());
        }
    }
    #[test]
    fn secret_fields_support_keep_remove_and_reject_embedded_defaults() {
        let mut secret: Field = serde_json::from_value(
            json!({"id":"key","label":"Key","type":"secret","required":true}),
        )
        .unwrap();
        validate_fields(&[secret.clone()]).unwrap();
        assert!(secret.validate(&json!(""), true).is_ok());
        assert!(secret.validate(&Value::Null, true).is_ok());
        assert!(secret.validate(&json!("a\nb"), true).is_err());
        secret.default = json!("do-not-embed-credentials");
        assert!(validate_fields(&[secret]).is_err());
        let textarea: Field = serde_json::from_value(
            json!({"id":"text","label":"Text","type":"textarea","required":true}),
        )
        .unwrap();
        assert!(textarea.validate(&json!("Line 1\n你好"), true).is_ok());
    }

    #[test]
    fn rejects_ambiguous_fields_and_invalid_defaults() {
        let mut schema = fields();
        schema.push(schema[0].clone());
        assert!(validate_fields(&schema).is_err());
        let mut schema = fields();
        schema[1].default = json!(4);
        assert!(validate_fields(&schema).is_err());
        let mut schema = fields();
        schema[3].choices.clear();
        assert!(validate_fields(&schema).is_err());
        let mut schema = fields();
        schema[1].min = Some(5.);
        assert!(validate_fields(&schema).is_err());
    }
    #[test]
    fn secret_scopes_cannot_reference_missing_or_secret_preferences() {
        for fields in [
            serde_json::json!([{"id":"key","label":"Key","type":"secret","secret_scope":["missing"]}]),
            serde_json::json!([{"id":"key","label":"Key","type":"secret","secret_scope":["key"]}]),
            serde_json::json!([{"id":"key","label":"Key","type":"text","secret_scope":["key"]}]),
        ] {
            assert!(
                validate_fields(&serde_json::from_value::<Vec<Field>>(fields).unwrap()).is_err()
            );
        }
    }
    #[gpui::test]
    fn password_copy_cut_and_undo_do_not_recover_a_cleared_secret(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let mut form = None;
        let (_root, cx) = cx.add_window_view(|window, cx| {
            let entity = cx.new(|cx| PluginForm::new(
                serde_json::from_value(serde_json::json!([{"id":"password","label":"Password","type":"password","required":true}])).unwrap(),
                Map::new(), "Submit".into(), window, cx));
            form = Some(entity.clone());
            gpui_component::Root::new(entity, window, cx)
        });
        let form = form.unwrap();
        let input = cx.update(|_, cx| form.read(cx).inputs[0].1.clone());
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx));
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("sentinel".into()));
        });
        cx.simulate_input("SYNTHETIC_PASSWORD");
        cx.dispatch_action(gpui_component::input::SelectAll);
        cx.dispatch_action(gpui_component::input::Copy);
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("sentinel")
            )
        });
        cx.dispatch_action(gpui_component::input::Cut);
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().as_deref(),
                Some("sentinel")
            )
        });
        cx.update(|_, cx| assert_eq!(input.read(cx).value().as_str(), "SYNTHETIC_PASSWORD"));
        form.update_in(cx, |form, window, cx| form.clear_secret_inputs(window, cx));
        let cleared = cx.update(|_, cx| form.read(cx).inputs[0].1.clone());
        assert_ne!(input.entity_id(), cleared.entity_id());
        cx.update(|window, cx| cleared.update(cx, |input, cx| input.focus(window, cx)));
        cx.dispatch_action(gpui_component::input::Undo);
        cx.dispatch_action(gpui_component::input::Redo);
        cx.update(|_, cx| assert_eq!(cleared.read(cx).value().as_str(), ""));
    }
}
