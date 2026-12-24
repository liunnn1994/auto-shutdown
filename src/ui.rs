//! NSH native views. Engine threads exchange owned snapshots and actions with the Win32 thread.
use crate::{
    config::Settings,
    events::{AppEvent, CountdownChoice, EventTx, HeartStatus},
};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender},
};
use nsh_base::theme;
use nsh_core::{
    element::{ImageSrc, Painter, canvas, input, svg},
    element::{LinkedSignal, linked_signal},
    prelude::*,
};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub status: HeartStatus,
    pub target: Option<String>,
    pub input: String,
    pub input_revision: u64,
    pub scanning: bool,
    pub autostart: bool,
    pub settings: Settings,
    pub hint: Option<(String, bool)>,
    pub settings_hint: Option<(String, bool)>,
    pub test_result: Option<Result<String, String>>,
    pub lost_detail: Option<String>,
    pub remaining: Option<u32>,
    pub countdown_id: u64,
}
struct Bridge {
    initial: Snapshot,
    updates: Mutex<Option<UnboundedReceiver<Snapshot>>>,
    events: EventTx,
}
static MAIN: OnceLock<Bridge> = OnceLock::new();
static COUNTDOWN: OnceLock<Bridge> = OnceLock::new();
pub fn initialize(initial: Snapshot, events: EventTx) -> [UnboundedSender<Snapshot>; 2] {
    [&MAIN, &COUNTDOWN].map(|slot| {
        let (tx, rx) = futures::channel::mpsc::unbounded();
        assert!(
            slot.set(Bridge {
                initial: initial.clone(),
                updates: Mutex::new(Some(rx)),
                events: events.clone()
            })
            .is_ok()
        );
        tx
    })
}
fn state(bridge: &'static Bridge) -> Signal<Snapshot> {
    let state = signal(bridge.initial.clone());
    let mut updates = bridge
        .updates
        .lock()
        .unwrap()
        .take()
        .expect("view mounted once");
    spawn(async move {
        while let Some(next) = updates.next().await {
            state.set(next);
        }
    });
    state
}
fn send(event: AppEvent) {
    let _ = MAIN.get().unwrap().events.unbounded_send(event);
}
pub const THEME: &str = include_str!("theme.json");

fn color(name: &str) -> AdaptiveColor {
    theme().color(name).expect("embedded theme token")
}

// kubai-icons 0.33.1 的 lineStill 导出，应用与托盘使用 power，许可见 assets/LICENSE-KUBAI。
const INFO_ICON: &str = include_str!("../assets/ui/info.svg");
const WARNING_ICON: &str = include_str!("../assets/ui/triangle-alert.svg");

#[derive(Clone, Copy)]
enum ButtonStyle {
    Outline,
    Primary,
    Danger,
    Secondary,
}
fn button(
    label: impl IntoReactive<SharedString>,
    disabled: impl IntoReactive<bool>,
    style: ButtonStyle,
    action: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let label = label.into_reactive();
    let disabled = disabled.into_reactive();
    let bg = move || match style {
        ButtonStyle::Outline => theme().card,
        ButtonStyle::Primary => theme().primary,
        ButtonStyle::Danger => color("danger-fill"),
        ButtonStyle::Secondary => theme().secondary,
    };
    let accessible = label.clone();
    nsh_base::button()
        .disabled(move || disabled.get())
        .accessibility_label(move || accessible.get())
        .h(px(32.))
        .items_center()
        .justify_center()
        .px(px(10.))
        .rounded(|| theme().radius)
        .bg(bg)
        .text_color(move || match style {
            ButtonStyle::Outline => theme().foreground,
            ButtonStyle::Primary => theme().primary_foreground,
            ButtonStyle::Danger => color("danger-foreground"),
            ButtonStyle::Secondary => theme().secondary_foreground,
        })
        .text_size(px(14.))
        .border_1()
        .border_color(move || {
            if matches!(style, ButtonStyle::Outline) {
                theme().input
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .focus(|s| s.border_color(|| theme().ring))
        .hover(move |s| {
            s.bg(match style {
                ButtonStyle::Outline => theme().accent,
                _ => bg().opacity(0.88),
            })
        })
        .active(|s| s.opacity(0.75))
        .disabled_style(|s| s.opacity(0.5))
        .child(text(move || label.get()))
        .on_press(action)
}
fn icon(markup: impl IntoReactive<SharedString>, size: f32) -> impl IntoElement {
    let markup = markup.into_reactive();
    svg(move || ImageSrc::svg_markup(&markup.get()))
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
}
fn panel() -> nsh_core::element::View {
    view()
        .flex_col()
        .p(px(16.))
        .gap(px(12.))
        .bg(|| theme().card)
        .border_1()
        .border_color(|| theme().border)
        .rounded(|| theme().radius)
}

fn caption(content: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(content)
        .text_size(px(12.))
        .text_color(|| theme().muted_foreground)
}

fn alert(message: impl Fn() -> Option<(String, AdaptiveColor)> + 'static) -> impl IntoElement {
    let message = computed(message);
    when(
        move || message.get().is_some(),
        move || {
            view()
                .flex_row()
                .items_start()
                .gap(px(8.))
                .p(px(10.))
                .rounded(|| theme().radius)
                .bg(move || {
                    message
                        .get()
                        .map(|m| m.1.opacity(0.1))
                        .unwrap_or_else(|| theme().card)
                })
                .text_color(move || {
                    message
                        .get()
                        .map(|m| m.1)
                        .unwrap_or_else(|| theme().foreground)
                })
                .child(icon(INFO_ICON, 16.))
                .child(
                    text(move || message.get().map(|m| m.0).unwrap_or_default())
                        .text_size(px(12.))
                        .flex_1()
                        .min_w(px(0.)),
                )
        },
    )
}
fn hint(value: Option<(String, bool)>) -> Option<(String, AdaptiveColor)> {
    value.map(|(message, error)| {
        (
            message,
            if error {
                theme().destructive
            } else {
                theme().primary
            },
        )
    })
}
fn valid_edit(value: &str) -> bool {
    value.is_empty() || crate::config::positive_seconds(value).is_some()
}
fn editor(
    label: &'static str,
    value: LinkedSignal<String>,
    disabled: impl IntoReactive<bool>,
    seconds: bool,
) -> impl IntoElement {
    let shown = linked_signal(move || value.get());
    let selection = stored((0, 0));
    let restoring = stored(false);
    let input_ref = element_ref();
    input()
        .label(label)
        .value(move || shown.get())
        .element_ref(&input_ref)
        .on_selection_change(move |s: &Selection| {
            if !restoring.get() {
                selection.replace((s.start, s.end));
            }
        })
        .disabled(disabled)
        .placeholder(
            if seconds {
                ""
            } else {
                "例如: radio://d86071"
            }
            .to_string(),
        )
        .on_change(move |next: &str| {
            if !seconds || valid_edit(next) {
                value.set(next.to_owned());
            } else {
                // NSH diffs controlled values: acknowledge the native edit before restoring it.
                shown.set(next.to_owned());
                restoring.replace(true);
                request_animation_frame(move |_| {
                    shown.set(value.get_untracked());
                    let (start, end) = selection.get();
                    input_ref.set_selection(start, end);
                    restoring.replace(false);
                });
            }
        })
        .h(px(32.))
        .px(px(8.))
        .flex_1()
        .min_w(px(0.))
        .bg(|| theme().card)
        .text_color(|| theme().foreground)
        .text_size(px(14.))
        .border_1()
        .border_color(|| theme().input)
        .rounded(|| theme().radius)
        .focus(|s| s.border_color(|| theme().ring))
        .disabled_style(|s| s.opacity(0.5))
}
fn status(status: HeartStatus) -> (&'static str, AdaptiveColor, &'static str) {
    match status {
        HeartStatus::NotConfigured => (
            "未启动监控",
            theme().muted_foreground,
            include_str!("../assets/ui/circle-pause.svg"),
        ),
        HeartStatus::Waiting => (
            "等待首次有效心跳",
            color("warning"),
            include_str!("../assets/ui/hourglass.svg"),
        ),
        HeartStatus::Connected => (
            "服务在线，心跳正常",
            color("success"),
            include_str!("../assets/ui/activity.svg"),
        ),
        HeartStatus::Unconfirmed => (
            "未收到认证应答，正在确认设备状态",
            color("warning"),
            include_str!("../assets/ui/circle-alert.svg"),
        ),
        HeartStatus::Lost => (
            "心跳丢失！服务可能已离线",
            theme().destructive,
            include_str!("../assets/ui/wifi-off.svg"),
        ),
    }
}
fn overview(state: Signal<Snapshot>) -> impl IntoElement {
    let heart = computed(move || status(state.with(|s| s.status)));
    let target = computed(move || state.with(|s| s.target.clone()));
    let heading = view()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .child(
            view()
                .flex_col()
                .gap(px(4.))
                .flex_1()
                .min_w(px(0.))
                .child(caption("监控目标"))
                .child(
                    text(move || target.get().unwrap_or_else(|| "未选择设备".into()))
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(18.)),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .rounded(|| theme().radius)
                .px(px(10.))
                .py(px(6.))
                .bg(move || heart.get().1.opacity(0.1))
                .text_color(move || heart.get().1)
                .child(icon(move || SharedString::from(heart.get().2), 16.))
                .child(text(move || heart.get().0).text_size(px(13.))),
        );
    panel()
        .child(heading)
        .child(alert(move || {
            state.with(|s| {
                s.lost_detail
                    .as_ref()
                    .map(|m| (format!("丢失原因：{m}"), theme().destructive))
            })
        }))
        .child(view().h(px(1.)).bg(|| theme().border))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .flex_col()
                        .gap(px(4.))
                        .child(text("开机启动"))
                        .child(caption("登录 Windows 后通过任务计划程序在后台运行")),
                )
                .child(autostart_switch(state)),
        )
}

fn autostart_switch(state: Signal<Snapshot>) -> impl IntoElement {
    const TRACK: &str = "w-10 h-6 rounded-full bg-switch-off checked:bg-primary p-0.5 \
        hover:opacity-90 active:opacity-75";
    nsh_base::switch()
        .checked(move || state.with(|s| s.autostart))
        .accessibility_label("开机启动")
        .track_class(TRACK)
        .thumb_class("w-5 h-5 rounded-full bg-primary-foreground checked:translate-x-4")
        .border_1()
        .border_color(AdaptiveColor::TRANSPARENT)
        .rounded(px(14.))
        .focus(|s| s.border_color(|| theme().ring))
        .on_change(|checked: &bool| send(AppEvent::ToggleAutostart(*checked)))
}

fn device_settings(state: Signal<Snapshot>, address: LinkedSignal<String>) -> impl IntoElement {
    let scanning = computed(move || state.with(|s| s.scanning));
    panel()
        .child(text("广播设备标识").font_weight(FontWeight::MEDIUM))
        .child(
            view()
                .flex_row()
                .gap(px(8.))
                .child(editor("广播设备标识", address, false, false))
                .child(button(
                    move || {
                        if scanning.get() {
                            "扫描中…"
                        } else {
                            "扫描开发板"
                        }
                    },
                    scanning,
                    ButtonStyle::Outline,
                    || send(AppEvent::Scan),
                )),
        )
        .child(caption("标识仅本次有效，重启后会重新扫描。"))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(8.))
                .child(button("测试", false, ButtonStyle::Outline, move || {
                    send(AppEvent::Test(address.get_untracked()))
                }))
                .child(button(
                    "启动监控",
                    false,
                    ButtonStyle::Primary,
                    move || send(AppEvent::StartMonitoring(address.get_untracked())),
                )),
        )
        .child(alert(move || {
            state.with(|s| s.test_result.clone()).map(|r| match r {
                Ok(m) => (m, color("success")),
                Err(m) => (m, theme().destructive),
            })
        }))
}

fn policy(
    state: Signal<Snapshot>,
    timeout: LinkedSignal<String>,
    countdown: LinkedSignal<String>,
) -> impl IntoElement {
    let locked = computed(move || state.with(|s| s.remaining.is_some()));
    let field = move |label: &'static str, value| {
        view()
            .flex_col()
            .flex_1()
            .gap(px(6.))
            .child(text(label))
            .child(view().flex_row().child(editor(label, value, locked, true)))
    };
    panel()
        .child(text("关机策略").font_weight(FontWeight::MEDIUM))
        .child(
            view()
                .flex_row()
                .gap(px(16.))
                .child(field("失联超时（秒）", timeout))
                .child(field("关机倒计时（秒）", countdown)),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(caption(move || {
                    if locked.get() {
                        "倒计时进行中，暂不可修改关机策略。"
                    } else {
                        "请输入大于 0 的整数，保存后生效。"
                    }
                }))
                .child(button("保存", locked, ButtonStyle::Primary, move || {
                    send(AppEvent::SaveSettings(
                        timeout.get_untracked(),
                        countdown.get_untracked(),
                    ))
                })),
        )
        .child(alert(move || hint(state.with(|s| s.settings_hint.clone()))))
}

fn configuration(state: Signal<Snapshot>) -> impl IntoElement {
    let open = signal(false);
    // Preserve drafts across collapse and heartbeat updates, even when a scan returns the same ID.
    let source = computed(move || state.with(|s| (s.input.clone(), s.input_revision)));
    let address = linked_signal(move || source.get().0);
    let settings = computed(move || state.with(|s| s.settings));
    let timeout = linked_signal(move || settings.get().heartbeat_timeout_seconds.to_string());
    let countdown = linked_signal(move || settings.get().countdown_seconds.to_string());
    view()
        .flex_col()
        .gap(px(12.))
        .child(
            nsh_base::button()
                .accessibility_label("配置")
                .expanded(move || Some(open.get()))
                .justify_center()
                .h(px(44.))
                .px(px(16.))
                .border_1()
                .bg(|| theme().card)
                .border_color(|| theme().border)
                .rounded(|| theme().radius)
                .hover(|s| s.bg(|| theme().accent))
                .focus(|s| s.border_color(|| theme().ring))
                .active(|s| s.opacity(0.8))
                .child(
                    view()
                        .flex_row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(text("配置").font_weight(FontWeight::MEDIUM))
                        .child(icon(
                            move || {
                                SharedString::from(if open.get() {
                                    include_str!("../assets/ui/chevron-up.svg")
                                } else {
                                    include_str!("../assets/ui/chevron-down.svg")
                                })
                            },
                            16.,
                        )),
                )
                .on_press(move || open.update(|value| *value = !*value)),
        )
        .child(when(open, move || {
            view()
                .flex_col()
                .gap(px(12.))
                .child(device_settings(state, address))
                .child(policy(state, timeout, countdown))
        }))
}

fn instructions(state: Signal<Snapshot>) -> impl IntoElement {
    let settings = computed(move || state.with(|s| s.settings));
    view().flex_col().gap(px(6.))
        .child(text("使用说明").font_weight(FontWeight::MEDIUM))
        .child(caption("开发板接市电，电脑接 UPS。无线广播认证无需路由器，也不会切换当前 Wi-Fi。"))
        .child(caption(move || {
            let s = settings.get();
            format!("连续 {} 秒未收到有效应答后，开始 {} 秒倒计时。到期自动关机，可取消、立即关机或推迟 30 秒再提醒。", s.heartbeat_timeout_seconds, s.countdown_seconds)
        }))
        .child(caption("关闭或最小化窗口会收进托盘。右键托盘图标可恢复窗口或退出。"))
}

fn surface() -> nsh_core::element::View {
    view()
        .flex_1()
        .flex_col()
        .bg(|| theme().background)
        .text_color(|| theme().foreground)
        .text_size(px(14.))
}

#[component]
pub fn MainView() -> impl IntoElement {
    let state = state(MAIN.get().unwrap());
    surface().child(titlebar()).child(
        scroll().flex_1().child(
            view()
                .flex_col()
                .p(px(16.))
                .gap(px(16.))
                .child(overview(state))
                .child(alert(move || hint(state.with(|s| s.hint.clone()))))
                .child(configuration(state))
                .child(instructions(state)),
        ),
    )
}
fn titlebar() -> impl IntoElement {
    use nsh_core::desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes};
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.height = Some(px(32.));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(bar);
    nsh_core::element::desktop::current_window().set(attributes);
    view()
        .h(px(32.))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .window_drag(true)
        .bg(|| theme().card)
        .child(text("自动关机守护").text_size(px(13.)).ml(px(12.)))
}
fn ring_fraction(remaining: u32, total: u32) -> f32 {
    (remaining as f32 / total.max(1) as f32).clamp(0., 1.)
}
fn ring(state: Signal<Snapshot>) -> impl IntoElement {
    use nsh_core::SvgPaint;
    use std::f32::consts::{FRAC_PI_2, TAU};
    let angle = animated_value(-FRAC_PI_2);
    let was_open = stored(false);
    effect(move || {
        let (remaining, total) = state.with(|s| (s.remaining, s.settings.countdown_seconds));
        let end = -FRAC_PI_2 + TAU * ring_fraction(remaining.unwrap_or(0), total);
        if !was_open.replace(remaining.is_some()) {
            angle.set(end);
        } else {
            angle.timing(end, 200., Easing::Bezier(0.2, 0., 0., 1.));
        }
    });
    view()
        .relative()
        .w(px(96.))
        .h(px(96.))
        .items_center()
        .justify_center()
        .text_color(|| theme().destructive)
        .role(AccessibilityRole::Progressbar)
        .label("关机倒计时进度")
        .accessibility_value(move || {
            Some(nsh_core::AccessibilityValue {
                min: Some(0.),
                max: Some(100.),
                now: Some(
                    100. * ring_fraction(
                        state.with(|s| s.remaining.unwrap_or(0)),
                        state.with(|s| s.settings).countdown_seconds,
                    ),
                ),
                ..Default::default()
            })
        })
        .child(
            canvas(
                Painter::new()
                    .stroke_style_from_view(SvgPaint::CurrentColor)
                    .line_width(5.)
                    .begin_path()
                    .arc(48., 48., 45.5, 0., TAU)
                    .stroke(),
            )
            .absolute()
            .w(px(96.))
            .h(px(96.))
            .opacity(0.2),
        )
        .child(
            canvas(
                Painter::new()
                    .stroke_style_from_view(SvgPaint::CurrentColor)
                    .line_width(5.)
                    .begin_path()
                    .arc(48., 48., 45.5, -FRAC_PI_2, &angle)
                    .stroke(),
            )
            .absolute()
            .w(px(96.))
            .h(px(96.)),
        )
        .child(
            text(move || state.with(|s| s.remaining.unwrap_or(0)).to_string())
                .text_size(px(40.))
                .font_weight(FontWeight::BOLD),
        )
}
#[component]
pub fn CountdownView() -> impl IntoElement {
    let state = state(COUNTDOWN.get().unwrap());
    surface().items_center().justify_center().p(px(20.)).child(
        view()
            .flex_col()
            .gap(px(16.))
            .items_center()
            .child(
                view()
                    .flex_row()
                    .gap(px(8.))
                    .items_center()
                    .window_drag(true)
                    .text_color(|| theme().destructive)
                    .child(icon(WARNING_ICON, 24.))
                    .child(
                        text("心跳失联警告")
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD),
                    ),
            )
            .child(
                text(move || {
                    format!(
                        "连续 {} 秒未收到有效认证应答，设备可能已断电或无线通信异常。",
                        state.with(|s| s.settings).heartbeat_timeout_seconds
                    )
                })
                .text_color(|| theme().muted_foreground),
            )
            .child(ring(state))
            .child(text("秒后自动关机").text_color(|| theme().muted_foreground))
            .child(
                view()
                    .flex_row()
                    .gap(px(8.))
                    .mt(px(8.))
                    .child(button("立即关机", false, ButtonStyle::Danger, move || {
                        send(AppEvent::ShutdownNow(state.with(|s| s.countdown_id)))
                    }))
                    .child(button("取消关机", false, ButtonStyle::Outline, || {
                        send(AppEvent::CountdownAction(CountdownChoice::Cancel))
                    }))
                    .child(button(
                        "稍后关机 (30s)",
                        false,
                        ButtonStyle::Secondary,
                        || send(AppEvent::CountdownAction(CountdownChoice::Later)),
                    )),
            ),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_theme_has_all_custom_colors() {
        let tokens = nsh_base::theme_overrides(THEME).unwrap();
        for name in [
            "success",
            "warning",
            "danger-fill",
            "danger-foreground",
            "switch-off",
        ] {
            assert!(tokens.color(name).is_some(), "missing {name}");
        }
    }

    #[test]
    fn progress_and_edit_validation_match_original_controls() {
        assert_eq!(ring_fraction(60, 60), 1.);
        assert_eq!(ring_fraction(30, 60), 0.5);
        assert_eq!(ring_fraction(0, 60), 0.);
        assert!(valid_edit(""));
        assert!(valid_edit("4294967295"));
        for invalid in ["0", "-1", "1.2", " 1", "4294967296"] {
            assert!(!valid_edit(invalid));
        }
    }
}
