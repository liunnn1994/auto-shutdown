//! NSH native views. Engine threads exchange owned snapshots and actions with the Win32 thread.
use crate::{
    config::Settings,
    events::{AppEvent, CountdownChoice, EventTx, HeartStatus},
};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedReceiver, UnboundedSender},
};
use nsh_core::{
    element::{ImageSrc, Painter, canvas, input, svg},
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
fn text(content: impl IntoReactive<SharedString>) -> nsh_core::element::Text {
    nsh_core::element::text(content).font_family("Microsoft YaHei UI")
}
// Colors and sizing follow gpui-component 0.8.1's default light/dark themes.
const BG: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x0a0a0a);
const FG: AdaptiveColor = AdaptiveColor::rgb(0x0a0a0a, 0xfafafa);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x737373, 0xa3a3a3);
const BORDER: AdaptiveColor = AdaptiveColor::rgb(0xe5e5e5, 0x262626);
const SECONDARY: AdaptiveColor = AdaptiveColor::rgb(0xe5e5e5, 0x262626);
const PRIMARY: AdaptiveColor = AdaptiveColor::rgb(0x171717, 0xfafafa);
const PRIMARY_FG: AdaptiveColor = AdaptiveColor::rgb(0xfafafa, 0x171717);
const DANGER: AdaptiveColor = AdaptiveColor::rgb(0xef4444, 0xf87171);
const INFO: AdaptiveColor = AdaptiveColor::rgb(0x06b6d4, 0x22d3ee);
const SUCCESS: AdaptiveColor = AdaptiveColor::rgb(0x22c55e, 0x4ade80);
const WARNING: AdaptiveColor = AdaptiveColor::rgb(0xeab308, 0xfacc15);
const INFO_ICON: &str = include_str!("../assets/ui/info.svg");
const WARNING_ICON: &str = include_str!("../assets/ui/triangle-alert.svg");
const CHECK_ICON: &str = include_str!("../assets/ui/circle-check.svg");

#[derive(Clone, Copy)]
enum ButtonStyle {
    Outline,
    Primary,
    Danger,
    Ghost,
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
    let (bg, fg) = match style {
        ButtonStyle::Outline => (BG, FG),
        ButtonStyle::Primary => (PRIMARY, PRIMARY_FG),
        ButtonStyle::Danger => (DANGER, AdaptiveColor::rgb(0xfafafa, 0xfafafa)),
        ButtonStyle::Ghost => (AdaptiveColor::TRANSPARENT, FG),
        ButtonStyle::Secondary => (SECONDARY, FG),
    };
    let accessible = label.clone();
    nsh_base::button()
        .disabled(move || disabled.get())
        .accessibility_label(move || accessible.get())
        .h(px(28.))
        .items_center()
        .justify_center()
        .px(px(10.))
        .rounded(px(6.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(14.))
        .border_1()
        .border_color(if matches!(style, ButtonStyle::Outline) {
            BORDER
        } else {
            AdaptiveColor::TRANSPARENT
        })
        .focus(|s| s.border_color(MUTED))
        .hover(move |s| {
            s.bg(match style {
                ButtonStyle::Ghost | ButtonStyle::Outline => SECONDARY,
                _ => bg.opacity(0.85),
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
fn tooltip(content: impl IntoReactive<SharedString>) -> AnyElement {
    let content = content.into_reactive();
    view()
        .bg(BG)
        .text_color(FG)
        .border_1()
        .border_color(BORDER)
        .rounded(px(6.))
        .px(px(10.))
        .py(px(6.))
        .max_w(px(380.))
        .child(text(move || content.get()).text_size(px(12.)))
        .into_element()
}
fn group(title: &'static str, content: impl IntoElement) -> impl IntoElement {
    view()
        .flex_col()
        .gap(px(8.))
        .when(!title.is_empty(), |v| {
            v.child(text(title).font_weight(FontWeight::MEDIUM))
        })
        .child(
            view()
                .flex_col()
                .p(px(16.))
                .gap(px(16.))
                .border_1()
                .border_color(BORDER)
                .rounded(px(8.))
                .child(content),
        )
}
fn alert(
    message: impl Fn() -> Option<(String, AdaptiveColor)> + 'static + Copy,
) -> impl IntoElement {
    when(
        move || message().is_some(),
        move || {
            view()
                .flex_row()
                .items_start()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(6.))
                .bg(move || message().map(|m| m.1.opacity(0.1)).unwrap_or(BG))
                .text_color(move || message().map(|m| m.1).unwrap_or(FG))
                .child(icon(INFO_ICON, 16.))
                .child(
                    text(move || message().map(|m| m.0).unwrap_or_default())
                        .text_size(px(12.))
                        .flex_1()
                        .min_w(px(0.)),
                )
        },
    )
}
fn hint(value: Option<(String, bool)>) -> Option<(String, AdaptiveColor)> {
    value.map(|(message, error)| (message, if error { DANGER } else { INFO }))
}
fn valid_edit(value: &str) -> bool {
    value.is_empty() || crate::config::positive_seconds(value).is_some()
}
fn editor(
    label: &'static str,
    value: Signal<String>,
    disabled: impl IntoReactive<bool>,
    seconds: bool,
) -> impl IntoElement {
    let shown = signal(value.get_untracked());
    effect(move || shown.set(value.get()));
    let selection = stored((0, 0));
    let restoring = stored(false);
    let input_ref = element_ref();
    let restore_ref = input_ref;
    input()
        .label(label)
        .value(shown)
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
                shown.set(next.to_owned());
            } else {
                // NSH diffs controlled values: acknowledge the native edit before restoring it.
                shown.set(next.to_owned());
                restoring.replace(true);
                let handle = restore_ref;
                request_animation_frame(move |_| {
                    shown.set(value.get_untracked());
                    let (start, end) = selection.get();
                    handle.set_selection(start, end);
                    restoring.replace(false);
                });
            }
        })
        .h(px(28.))
        .px(px(8.))
        .flex_1()
        .min_w(px(0.))
        .bg(BG)
        .text_color(FG)
        .text_size(px(14.))
        .border_1()
        .border_color(BORDER)
        .rounded(px(6.))
        .focus(|s| s.border_color(MUTED))
        .disabled_style(|s| s.opacity(0.5))
}
fn status(status: HeartStatus) -> (&'static str, AdaptiveColor, &'static str) {
    match status {
        HeartStatus::NotConfigured => ("尚未选择监控设备", MUTED, INFO_ICON),
        HeartStatus::Waiting => (
            "等待首次有效心跳",
            WARNING,
            include_str!("../assets/ui/battery-charging.svg"),
        ),
        HeartStatus::Connected => ("服务在线，心跳正常", SUCCESS, CHECK_ICON),
        HeartStatus::Unconfirmed => ("未收到认证应答，正在确认设备状态", WARNING, INFO_ICON),
        HeartStatus::Lost => ("心跳丢失！服务可能已离线", DANGER, WARNING_ICON),
    }
}
#[component]
pub fn MainView() -> impl IntoElement {
    let state = state(MAIN.get().unwrap());
    let address = signal(String::new());
    let timeout = signal(
        state
            .get_untracked()
            .settings
            .heartbeat_timeout_seconds
            .to_string(),
    );
    let countdown = signal(state.get_untracked().settings.countdown_seconds.to_string());
    let open = signal(false);
    let last_address = stored((String::new(), 0));
    effect(move || {
        let snapshot = state.get();
        let next = (snapshot.input, snapshot.input_revision);
        if last_address.get() != next {
            last_address.replace(next.clone());
            address.set(next.0);
        }
    });
    view().flex_1().flex_col().bg(BG).text_color(FG).font_family("Microsoft YaHei UI").text_size(px(14.))
        .child(titlebar())
        .child(scroll().flex_1().child(view().flex_col().p(px(16.)).gap(px(16.))
            .child(group("", view().flex_row().items_center().justify_between()
                .child(view().flex_col().gap(px(4.)).flex_1().min_w(px(0.))
                    .child(text("监控目标").text_color(MUTED).text_size(px(12.)))
                    .child(text(move || state.get().target.unwrap_or_else(|| "尚未选择监控设备".into())).text_size(px(18.)).font_weight(FontWeight::BOLD)))
                .child(view().tooltip(tooltip(move || SharedString::from(status(state.get().status).0)))
                    .child(nsh_base::button().accessibility_label(move || Some(SharedString::from(status(state.get().status).0)))
                        .w(px(32.)).h(px(32.)).items_center().justify_center().rounded(px(6.)).hover(|s| s.bg(SECONDARY))
                        .text_color(move || status(state.get().status).1)
                        .child(icon(move || SharedString::from(status(state.get().status).2), 16.))))))
            .child(alert(move || state.get().lost_detail.map(|m| (format!("丢失原因: {m}"), DANGER))))
            .child(group("", view().flex_row().items_center().gap(px(12.))
                .child(view().flex_col().gap(px(4.)).flex_1().min_w(px(0.))
                    .child(text("开机启动"))
                    .child(text("登录 Windows 后自动在后台运行（写入任务计划程序，无需管理员权限）").text_color(MUTED).text_size(px(12.))))
                .child(nsh_base::switch().checked(move || state.get().autostart).accessibility_label("开机启动")
                    .track_class("w-9 h-5 rounded-full bg-neutral-300 checked:bg-primary p-0.5")
                    .thumb_class("w-4 h-4 rounded-full bg-white checked:translate-x-4")
                    .focus(|s| s.opacity(0.75))
                    .on_change(|checked: &bool| send(AppEvent::ToggleAutostart(*checked))))))
            .child(view().flex_col()
                .child(nsh_base::button().accessibility_label("配置").justify_center().h(px(44.)).px(px(16.)).border_1().border_color(BORDER).rounded(px(6.))
                    .hover(|s| s.bg(SECONDARY)).focus(|s| s.border_color(MUTED))
                    .child(view().flex_row().w_full().items_center().justify_between()
                        .child(text("配置"))
                        .child(icon(move || -> SharedString { if open.get() { include_str!("../assets/ui/chevron-up.svg") } else { include_str!("../assets/ui/chevron-down.svg") }.into() }, 16.)))
                    .on_press(move || open.set(!open.get_untracked())))
                .child(when(open, move || view().flex_col().pt(px(12.)).gap(px(16.))
                    .child(group("设备配置", view().flex_col().gap(px(8.))
                        .child(view().flex_row().items_center().gap(px(4.))
                            .child(text("广播设备标识"))
                            .child(view().tooltip(tooltip("地址不会保存，重启后重新扫描，避免继续监控旧设备。"))
                                .child(nsh_base::button().accessibility_label("广播设备标识说明").w(px(20.)).h(px(20.)).items_center().justify_center()
                                    .child(icon(include_str!("../assets/ui/circle-question-mark.svg"), 14.)).text_color(MUTED))))
                        .child(editor("广播设备标识", address, false, false))
                        .child(view().flex_row().gap(px(8.))
                            .child(button(move || -> SharedString { if state.get().scanning { "扫描中…" } else { "扫描开发板" }.into() }, move || state.get().scanning, ButtonStyle::Outline, || send(AppEvent::Scan)))
                            .child(button("测试", false, ButtonStyle::Outline, move || send(AppEvent::Test(address.get_untracked()))))
                            .child(button("启动监控", false, ButtonStyle::Outline, move || send(AppEvent::StartMonitoring(address.get_untracked())))))))
                    .child(alert(move || state.get().test_result.map(|r| match r { Ok(m) => (m, SUCCESS), Err(m) => (m, DANGER) })))
                    .child(view().flex_col().gap(px(8.))
                        .child(group("关机策略", view().flex_col().gap(px(12.))
                            .child(view().flex_row().items_center().gap(px(12.)).child(text("失联超时（秒）").w(px(130.)))
                                .child(editor("失联超时（秒）", timeout, move || state.get().remaining.is_some(), true)))
                            .child(view().flex_row().items_center().gap(px(12.)).child(text("关机倒计时（秒）").w(px(130.)))
                                .child(editor("关机倒计时（秒）", countdown, move || state.get().remaining.is_some(), true)))))
                        .child(text(move || if state.get().remaining.is_some() { "倒计时进行中，暂不可修改关机策略。" } else { "请输入大于 0 的整数，点击保存后生效。" }).text_color(MUTED).text_size(px(12.))))
                    .child(alert(move || hint(state.get().settings_hint)))
                    .child(view().flex_row().justify_end().child(button("保存", move || state.get().remaining.is_some(), ButtonStyle::Primary,
                        move || send(AppEvent::SaveSettings(timeout.get_untracked(), countdown.get_untracked()))))))))
            .child(alert(move || hint(state.get().hint)))
            .child(view().flex_col().gap(px(4.)).text_size(px(12.)).text_color(MUTED)
                .child(text("使用说明").text_color(FG).text_size(px(14.)).mb(px(4.)))
                .child(text("1. 开发板插在普通市电上，电脑由 UPS 供电；开发板广播无需连接路由器；"))
                .child(text("2. 电脑周期扫描无线广播，通过随机挑战认证在线状态，不切换当前 Wi-Fi；"))
                .child(text(move || format!("3. 如果连续 {} 秒没有有效应答，按失联策略弹出 {} 秒关机倒计时；", state.get().settings.heartbeat_timeout_seconds, state.get().settings.countdown_seconds)))
                .child(text("4. 倒计时无人干预会自动关机；也可选择立即关机 / 取消 / 稍后（30 秒后再次提醒）。"))
                .child(view().h(px(1.)).bg(BORDER).my(px(4.)))
                .child(text("提示: 关闭或最小化窗口都会收进托盘；右键托盘图标可显示窗口或退出。")))))
}
fn titlebar() -> impl IntoElement {
    nsh_core::element::desktop::set_title_bar(
        nsh_core::desktop::TitleBarStyle::Hidden,
        Some(px(32.)),
    );
    view()
        .h(px(32.))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .window_drag(true)
        .bg(AdaptiveColor::rgb(0xf8f8f8, 0x171717))
        .child(text("自动关机守护").text_size(px(13.)).ml(px(12.)))
}
fn ring_fraction(remaining: u32, total: u32) -> f32 {
    (remaining as f32 / total.max(1) as f32).clamp(0., 1.)
}
fn ring(state: Signal<Snapshot>) -> impl IntoElement {
    use nsh_core::SvgPaint;
    use std::f32::consts::{FRAC_PI_2, TAU};
    let angle = animated_value(-FRAC_PI_2);
    let animated = angle;
    let was_open = stored(false);
    effect(move || {
        let s = state.get();
        let end = -FRAC_PI_2
            + TAU * ring_fraction(s.remaining.unwrap_or(0), s.settings.countdown_seconds);
        if !was_open.replace(s.remaining.is_some()) {
            animated.set(end);
        } else {
            animated.timing(end, 200., Easing::Bezier(0.2, 0., 0., 1.));
        }
    });
    // gpui's Size::Size(128px) renders at 0.75 scale: 96px diameter, 5px stroke.
    view()
        .relative()
        .w(px(96.))
        .h(px(96.))
        .items_center()
        .justify_center()
        .text_color(DANGER)
        .role(AccessibilityRole::Progressbar)
        .label("关机倒计时进度")
        .accessibility_value(move || {
            Some(nsh_core::AccessibilityValue {
                min: Some(0.),
                max: Some(100.),
                now: Some(
                    100. * ring_fraction(
                        state.get().remaining.unwrap_or(0),
                        state.get().settings.countdown_seconds,
                    ),
                ),
                text: None,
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
            text(move || state.get().remaining.unwrap_or(0).to_string())
                .text_size(px(40.))
                .font_weight(FontWeight::BOLD),
        )
}
#[component]
pub fn CountdownView() -> impl IntoElement {
    let state = state(COUNTDOWN.get().unwrap());
    view()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .bg(BG)
        .text_color(FG)
        .font_family("Microsoft YaHei UI")
        .text_size(px(14.))
        .child(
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
                        .text_color(DANGER)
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
                            state.get().settings.heartbeat_timeout_seconds
                        )
                    })
                    .text_color(MUTED),
                )
                .child(ring(state))
                .child(text("秒后自动关机").text_color(MUTED))
                .child(
                    view()
                        .flex_row()
                        .gap(px(8.))
                        .mt(px(8.))
                        .child(
                            button("立即关机", false, ButtonStyle::Danger, || {
                                send(AppEvent::ShutdownNow)
                            })
                            .h(px(32.)),
                        )
                        .child(
                            button("取消关机", false, ButtonStyle::Ghost, || {
                                send(AppEvent::CountdownAction(CountdownChoice::Cancel))
                            })
                            .h(px(32.)),
                        )
                        .child(
                            button("稍后关机 (30s)", false, ButtonStyle::Secondary, || {
                                send(AppEvent::CountdownAction(CountdownChoice::Later))
                            })
                            .h(px(32.)),
                        ),
                ),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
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
