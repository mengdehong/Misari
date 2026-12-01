use crate::{Message, desktop::Desktop, palette};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Styled, Subscription, Window, div, rems, rgb, rgba,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct Controls {
    focus: HashMap<String, FocusHandle>,
    inputs: HashMap<String, TextField>,
    sliders: HashMap<String, SliderField>,
    seen: HashSet<String>,
    in_grid: Option<FocusHandle>,
}

struct TextField {
    state: Entity<InputState>,
    _subscription: Subscription,
    expected: String,
    placeholder: String,
    submit: Option<Message>,
}

struct SliderField {
    state: Entity<SliderState>,
    _subscription: Subscription,
    expected: SliderValue,
}

pub(crate) struct InputValue<'a> {
    pub placeholder: &'a str,
    pub text: &'a str,
}

impl Controls {
    pub fn begin(&mut self) {
        self.seen.clear();
        self.in_grid = None;
    }

    pub fn end(&mut self) {
        self.focus.retain(|key, _| self.seen.contains(key));
        self.inputs.retain(|key, _| self.seen.contains(key));
        self.sliders.retain(|key, _| self.seen.contains(key));
    }

    pub fn focus_handle(&mut self, id: &str, cx: &mut Context<Desktop>) -> FocusHandle {
        self.seen.insert(id.to_owned());
        self.focus
            .entry(id.into())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    pub fn set_grid_focus(&mut self, focus: FocusHandle) {
        self.in_grid = Some(focus);
    }

    pub fn in_grid(&self, window: &Window, cx: &App) -> bool {
        self.in_grid
            .as_ref()
            .is_some_and(|handle| handle.contains_focused(window, cx))
            || self.inputs.get("search").is_some_and(|field| {
                let input = field.state.read(cx);
                input.focus_handle(cx).is_focused(window) && !input.is_composing()
            })
    }

    pub fn focus(&self, id: &str, window: &mut Window, cx: &mut App) -> bool {
        let handle = self.focus.get(id).cloned().or_else(|| {
            self.inputs
                .get(id)
                .map(|field| field.state.read(cx).focus_handle(cx))
        });
        if let Some(handle) = handle {
            window.focus(&handle, cx);
            true
        } else {
            false
        }
    }

    pub fn input(
        &mut self,
        id: &str,
        value: InputValue<'_>,
        on_change: impl Fn(String) -> Message + 'static,
        submit: Option<Message>,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Input {
        let InputValue {
            placeholder,
            text: value,
        } = value;
        self.seen.insert(id.into());
        let key = id.to_owned();
        let field = self.inputs.entry(key.clone()).or_insert_with(|| {
            let state = cx.new(|cx| {
                let mut input = InputState::new(window, cx).placeholder(placeholder.to_owned());
                input.set_value(value.to_owned(), window, cx);
                input
            });
            let subscription =
                cx.subscribe_in(&state, window, move |desktop, input, event, window, cx| {
                    let input = input.read(cx);
                    if input.is_composing() {
                        return;
                    }
                    let message = match event {
                        InputEvent::Change => Some(on_change(input.value().to_string())),
                        InputEvent::PressEnter { .. } => desktop
                            .controls
                            .inputs
                            .get(&key)
                            .and_then(|slot| slot.submit.clone()),
                        _ => None,
                    };
                    if let Some(message) = message {
                        desktop.dispatch(message, window, cx);
                    }
                });
            TextField {
                state,
                _subscription: subscription,
                expected: value.into(),
                placeholder: placeholder.into(),
                submit: None,
            }
        });
        field.submit = submit;
        if field.placeholder != placeholder {
            field.placeholder = placeholder.into();
            field.state.update(cx, |input, cx| {
                input.set_placeholder(placeholder.to_owned(), window, cx);
            });
        }
        if field.expected != value {
            field.expected.clear();
            field.expected.push_str(value);
            if field.state.read(cx).value().as_ref() != value {
                field.state.update(cx, |input, cx| {
                    input.set_value(value.to_owned(), window, cx)
                });
            }
        }
        Input::new(&field.state)
            .w_full()
            .h(rems(2.4))
            .px(rems(0.65))
            .appearance(false)
            .focus_bordered(true)
            .rounded(rems(0.68))
            .bg(rgb(palette::CARD))
            .border_1()
            .border_color(rgba(palette::LINE))
    }

    pub fn slider(
        &mut self,
        id: &str,
        initial: SliderState,
        on_change: impl Fn(f32) -> Message + 'static,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Slider {
        self.seen.insert(id.into());
        let value = initial.value();
        let field = self.sliders.entry(id.into()).or_insert_with(|| {
            let state = cx.new(|_| initial);
            let subscription =
                cx.subscribe_in(&state, window, move |desktop, _, event, window, cx| {
                    if let SliderEvent::Change(SliderValue::Single(value)) = event {
                        desktop.dispatch(on_change(*value), window, cx);
                    }
                });
            SliderField {
                state,
                _subscription: subscription,
                expected: value,
            }
        });
        if field.expected != value {
            field.expected = value;
            if field.state.read(cx).value() != value {
                field
                    .state
                    .update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        }
        Slider::new(&field.state)
    }
}

pub(crate) fn choice(
    id: &str,
    selected: &str,
    options: impl IntoIterator<Item = (String, Message)>,
    cx: &Context<Desktop>,
) -> AnyElement {
    let options: Vec<_> = options.into_iter().collect();
    let selected = selected.to_owned();
    let view = cx.weak_entity();
    Button::new(id.to_owned())
        .secondary()
        .small()
        .h(rems(2.25))
        .px(rems(0.7))
        .accessibility_label(selected.clone())
        .w_full()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .w_full()
                .justify_between()
                .child(selected.clone())
                .child(crate::icons::icon(crate::icons::Icon::ChevronDown).size(rems(0.75))),
        )
        .disabled(options.is_empty())
        .dropdown_menu(move |menu, _, _| {
            options.iter().fold(menu, |menu, (label, message)| {
                let this = view.clone();
                let message = message.clone();
                menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(label == &selected)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |desktop, cx| {
                                desktop.dispatch(message.clone(), window, cx)
                            });
                        }),
                )
            })
        })
        .into_any_element()
}

pub(crate) fn space() -> gpui::Div {
    div().flex_1()
}
