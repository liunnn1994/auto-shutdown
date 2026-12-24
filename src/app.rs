use std::time::{Duration, Instant};

use crate::config::{Settings, positive_seconds};
use crate::countdown::Countdown;
use crate::events::{AppEvent, CountdownChoice, HeartStatus, MonitorCommand};
use crate::protocol::SNOOZE_LATER_SECONDS;
use crate::win32;
use futures::channel::mpsc::UnboundedSender;

/// 主窗口标题（同时用于 Win32 按标题查找窗口，必须全局唯一）
#[cfg(not(test))]
pub const MAIN_WINDOW_TITLE: &str = "自动关机守护 - 心跳失联自动关机";
#[cfg(test)]
pub const MAIN_WINDOW_TITLE: &str = "NSH regression - MAIN_WINDOW_TITLE";

// ---------------------------------------------------------------------------
// 广播设备每次启动重新发现；关机策略独立持久化。
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 主视图 + 主控
// ---------------------------------------------------------------------------

pub struct AppModel {
    /// 心跳状态（界面展示用）
    status: HeartStatus,
    /// 心跳丢失时的错误详情（展示用）
    lost_detail: Option<String>,
    /// 广播设备标识输入框
    input: String,
    input_revision: u64,
    timeout_input: String,
    countdown_input: String,
    settings: Settings,
    settings_hint: Option<(String, bool)>,
    /// 生效中的广播设备标识
    saved_server: Option<String>,
    pending_targets: usize,
    /// 是否正在扫描广播
    scanning: bool,
    /// 最近一次“测试”的结果
    test_result: Option<Result<String, String>>,
    /// 开机启动（任务计划程序中的计划任务是否存在）
    autostart: bool,
    /// 界面提示信息（Some(文本, 是否为错误)）
    hint: Option<(String, bool)>,
    /// 当前打开的倒计时弹窗（None 表示未打开）
    countdown: Option<Countdown>,
    countdown_id: u64,
    /// 冷却期：在此之前不要再次弹出倒计时（用户点了取消/稍后）
    snooze_until: Option<Instant>,
    /// 下行命令通道（发给心跳监控线程）
    cmds: UnboundedSender<MonitorCommand>,
    #[cfg(test)]
    shutdowns: usize,
}

impl AppModel {
    pub fn new(cmds: UnboundedSender<MonitorCommand>, settings: Settings) -> Self {
        let _ = cmds.unbounded_send(MonitorCommand::Scan);
        Self {
            status: HeartStatus::NotConfigured,
            lost_detail: None,
            input_revision: 0,
            input: String::new(),
            timeout_input: settings.heartbeat_timeout_seconds.to_string(),
            countdown_input: settings.countdown_seconds.to_string(),
            settings,
            settings_hint: None,
            saved_server: None,
            pending_targets: 0,
            scanning: true,
            test_result: None,
            autostart: {
                #[cfg(not(test))]
                {
                    crate::autostart::is_enabled()
                }
                #[cfg(test)]
                {
                    false
                }
            },
            hint: Some((
                "正在扫描开发板无线广播并验证随机挑战，请稍候…".into(),
                false,
            )),
            countdown: None,
            countdown_id: 0,
            snooze_until: None,
            cmds,
            #[cfg(test)]
            shutdowns: 0,
        }
    }

    // -----------------------------------------------------------------
    // 事件分发（UI 事件主循环在 main.rs，逐条调用到这里）
    // -----------------------------------------------------------------

    pub fn handle_event(&mut self, event: AppEvent) {
        match event {
            // 同一监控线程按 FIFO 发送结果和切换确认，连续重选同一地址也要等最后一次确认。
            AppEvent::TargetApplied => self.pending_targets -= 1,
            AppEvent::HeartbeatOk | AppEvent::HeartbeatUnconfirmed { .. }
            | AppEvent::HeartbeatLost { .. } | AppEvent::ScanFinished(_)
                if self.pending_targets != 0 => {}
            AppEvent::HeartbeatOk => self.on_heartbeat_ok(),
            AppEvent::HeartbeatUnconfirmed { detail } => {
                crate::log_warn!("最新广播认证未确认，界面切换为等待确认: {detail}");
                self.status = HeartStatus::Unconfirmed;
                self.lost_detail = Some(detail);
                self.hint = Some((
                    format!(
                        "未收到最新认证应答，正在确认设备状态；持续失联 {} 秒后才会启动关机倒计时。",
                        self.settings.heartbeat_timeout_seconds
                    ),
                    false,
                ));
            }
            AppEvent::HeartbeatLost { detail } => self.on_heartbeat_lost(detail),
            AppEvent::ScanFinished(result) => self.on_scan_finished(result),
            AppEvent::TestFinished(result) => {
                match &result {
                    Ok(msg) => crate::log_info!("手动测试成功: {msg}"),
                    Err(msg) => crate::log_warn!("手动测试失败: {msg}"),
                }
                self.test_result = Some(result);
            }
            AppEvent::TrayShow => {
                crate::log_info!("托盘：显示主窗口");
                win32::show_window(MAIN_WINDOW_TITLE);
            }
            AppEvent::Quit => {}
            AppEvent::Scan => self.start_scan(),
            AppEvent::Test(addr) => {
                self.input = addr;
                self.start_test();
            }
            AppEvent::StartMonitoring(addr) => {
                self.input = addr;
                self.start_monitoring();
            }
            AppEvent::SaveSettings(timeout, countdown) => {
                self.timeout_input = timeout;
                self.countdown_input = countdown;
                self.save_settings();
            }
            AppEvent::ToggleAutostart(checked) => self.toggle_autostart(checked),
            AppEvent::AutostartChanged(enabled) => {
                // 托盘菜单切换了开机启动，同步主界面开关
                crate::log_info!("开机启动已切换为: {enabled}");
                self.autostart = enabled;
            }
            // 窗口已收进托盘：清掉临时的测试结果，下次打开时界面是干净的
            AppEvent::WindowHidden => {
                self.test_result = None;
            }
            AppEvent::ShutdownNow(id) => {
                if self.countdown_id == id {
                    crate::log_info!("收到立即关机按钮事件，倒计时编号 {id}");
                    self.shutdown();
                }
            }
            AppEvent::CountdownAction(choice) => self.on_countdown_choice(choice),
        }
    }

    /// 心跳恢复：更新状态、关闭倒计时弹窗、清除冷却期
    fn on_heartbeat_ok(&mut self) {
        if self.status != HeartStatus::Connected {
            crate::log_info!("心跳恢复，状态置为“服务在线”");
            self.status = HeartStatus::Connected;
            self.lost_detail = None;
            // 状态徽章已经表达“服务在线”，提示行清空避免重复
            self.hint = None;
        }
        // 若倒计时还开着（服务在倒计时期间恢复了），直接关掉它
        if self.countdown.is_some() {
            crate::log_info!("服务在倒计时期间恢复，自动关闭倒计时弹窗");
        }
        self.close_countdown();
        self.snooze_until = None;
    }

    /// 心跳丢失超过阈值：置状态，按冷却期决定是否立即弹窗
    fn on_heartbeat_lost(&mut self, detail: String) {
        crate::log_error!("收到心跳失联事件: {detail}");
        self.status = HeartStatus::Lost;
        self.lost_detail = Some(detail);
        self.try_open_countdown();
    }

    /// 扫描完成：找到设备则自动填入地址并直接启用监控；
    /// 没找到则提示用户手动输入。
    fn on_scan_finished(&mut self, result: Result<Vec<crate::events::Device>, String>) {
        self.scanning = false;
        match result {
            Ok(devices) if devices.is_empty() => {
                crate::log_info!("扫描完成：未发现心跳服务");
                self.hint = Some((
                    "未发现通过认证的开发板广播。请确认两端均为 ASR2 版本、无线网卡开启且允许定位访问；将继续扫描。".into(),
                    false,
                ));
            }
            Ok(devices) => {
                let first = devices[0].clone();
                crate::log_info!(
                    "扫描完成：发现 {} 台设备，取第一台 {}（{}）",
                    devices.len(),
                    first.name,
                    first.addr
                );
                // 把找到的地址填入输入框
                self.input = first.addr.clone();
                self.input_revision += 1;
                // 扫描应答经过了加密握手校验，可以直接信任并启用监控
                self.apply_server(first.addr.clone());
                self.hint = Some((
                    format!(
                        "发现 {} 台设备：{}（{}），已选择并开始监控。",
                        devices.len(),
                        first.name,
                        first.addr
                    ),
                    false,
                ));
            }
            Err(err) => {
                crate::log_warn!("扫描失败: {err}");
                self.hint = Some((format!("扫描失败: {err}"), true));
            }
        }
    }

    /// 切换监控目标（仅内存生效，不落盘）
    fn apply_server(&mut self, addr: String) {
        crate::log_info!("监控目标设置为 {addr}（等待首次连通）");
        self.close_countdown();
        self.snooze_until = None;
        self.saved_server = Some(addr.clone());
        self.scanning = false;
        self.pending_targets += 1;
        self.status = HeartStatus::Waiting;
        self.lost_detail = None;
        let _ = self
            .cmds
            .unbounded_send(MonitorCommand::SetTarget(Some(addr)));
    }

    /// 用户在倒计时弹窗上做出了选择
    fn on_countdown_choice(&mut self, choice: CountdownChoice) {
        if self.countdown.is_none() {
            return;
        }
        match choice {
            CountdownChoice::Cancel => {
                crate::log_info!("用户在倒计时弹窗上选择：取消关机（心跳恢复前不再提醒）");
                // 取消关机：本次彻底不提醒了。心跳监控线程在“恢复 -> 再次丢失”
                // 之前不会重复上报丢失事件，因此这里只需关窗，无需定时重弹；
                // 下次心跳恢复（HeartbeatOk）后自动复位，重新进入失联监测。
                self.close_countdown();
                self.snooze_until = None;
                self.hint = Some((
                    format!(
                        "已取消本次关机。心跳恢复后会重新开始监测，若再次失联超过 {} 秒将再次提醒。",
                        self.settings.heartbeat_timeout_seconds
                    ),
                    false,
                ));
            }
            CountdownChoice::Later => {
                crate::log_info!(
                    "用户在倒计时弹窗上选择：稍后关机（{SNOOZE_LATER_SECONDS} 秒后重弹）"
                );
                // 稍后关机：关闭弹窗并安排 30 秒后重新弹出完整倒计时
                self.close_countdown();
                self.snooze_until = None;
                self.hint = Some((
                    format!("将在 {SNOOZE_LATER_SECONDS} 秒后再次弹出关机倒计时。"),
                    false,
                ));
                self.snooze_until =
                    Some(Instant::now() + Duration::from_secs(SNOOZE_LATER_SECONDS));
            }
        }
    }

    /// 若当前处于“心跳丢失”状态且没有弹窗在展示，打开倒计时弹窗
    fn try_open_countdown(&mut self) {
        if self.status != HeartStatus::Lost || self.countdown.is_some() {
            return;
        }
        if let Some(until) = self.snooze_until
            && Instant::now() < until
        {
            return;
        }
        self.snooze_until = None;
        self.countdown_id += 1;
        self.countdown = Some(Countdown::new(
            self.settings.countdown_seconds,
            Instant::now(),
        ));
        crate::log_warn!(
            "已弹出关机倒计时窗口（{} 秒）",
            self.settings.countdown_seconds
        );
        // 弹窗时同步主界面的提示
        self.hint = Some(("检测到心跳服务失联，已弹出关机倒计时！".into(), true));
    }

    /// 关闭倒计时弹窗（如果开着）
    fn close_countdown(&mut self) {
        self.countdown = None;
    }

    /// 执行 Windows 关机命令
    fn shutdown(&mut self) {
        if self.countdown.is_none() {
            return;
        }
        self.close_countdown();
        self.hint = Some(("正在执行关机…".into(), false));
        #[cfg(not(test))]
        crate::log_error!("触发系统关机（shutdown /s /t 0）");
        #[cfg(test)]
        crate::log_info!("测试替身：记录关机请求，不执行系统命令");
        #[cfg(not(test))]
        let result = {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("shutdown.exe")
                .args(["/s", "/t", "0", "/c", "自动关机守护：心跳失联自动关机"])
                .creation_flags(0x08000000)
                .output()
                .and_then(|output| {
                    if output.status.success() {
                        Ok(())
                    } else {
                        Err(std::io::Error::other(format!(
                            "{}: {}",
                            output.status,
                            String::from_utf8_lossy(&output.stderr)
                        )))
                    }
                })
        };
        #[cfg(test)]
        let result: std::io::Result<()> = {
            self.shutdowns += 1;
            Ok(())
        };
        if let Err(e) = result {
            crate::log_error!("关机命令执行失败: {e}");
            self.hint = Some((format!("关机命令执行失败: {e}"), true));
        }
    }

    // -----------------------------------------------------------------
    // 界面按钮回调
    // -----------------------------------------------------------------

    fn save_settings(&mut self) {
        // 已打开的倒计时使用打开时的配置，期间不允许改策略。
        if self.countdown.is_some() {
            return;
        }
        let timeout = positive_seconds(&self.timeout_input);
        let countdown = positive_seconds(&self.countdown_input);
        let (Some(timeout), Some(countdown)) = (timeout, countdown) else {
            self.settings_hint = Some(("请输入大于 0 的整数（最大 4294967295 秒）。".into(), true));
            return;
        };
        let settings = Settings {
            heartbeat_timeout_seconds: timeout,
            countdown_seconds: countdown,
        };
        if settings == self.settings {
            self.settings_hint = Some(("配置未修改。".into(), false));
            return;
        }
        match settings.save() {
            Ok(()) => {
                self.settings = settings;
                let _ = self
                    .cmds
                    .unbounded_send(MonitorCommand::SetTimeout(timeout));
                crate::log_info!("已保存关机策略：失联 {timeout} 秒，倒计时 {countdown} 秒");
                if self.status == HeartStatus::Unconfirmed {
                    self.hint = Some((
                        format!(
                            "未收到最新认证应答，正在确认设备状态；持续失联 {timeout} 秒后才会启动关机倒计时。"
                        ),
                        false,
                    ));
                }
                self.settings_hint = Some(("配置已保存并生效。".into(), false));
            }
            Err(error) => {
                crate::log_error!("保存关机策略失败: {error}");
                self.settings_hint = Some((format!("保存失败，继续使用原配置：{error}"), true));
            }
        }
    }

    /// “扫描开发板”按钮
    fn start_scan(&mut self) {
        self.scanning = true;
        self.hint = Some(("正在扫描并认证开发板无线广播，请稍候…".into(), false));
        let _ = self.cmds.unbounded_send(MonitorCommand::Scan);
    }

    /// “测试”按钮：对输入框中的地址做一次完整的心跳握手
    fn start_test(&mut self) {
        let addr = self.input.trim().to_string();
        if addr.is_empty() {
            self.test_result = Some(Err("请先输入广播设备标识".into()));
            return;
        }
        self.test_result = Some(Err("测试中…".into()));
        let _ = self.cmds.unbounded_send(MonitorCommand::Test(addr));
    }

    /// “启动监控”按钮：切换本次运行的监控目标
    fn start_monitoring(&mut self) {
        let addr = self.input.trim().to_string();
        if addr.is_empty() {
            self.hint = Some(("请先输入广播设备标识".into(), true));
            return;
        }
        if let Err(error) = crate::radio_protocol::target_id(&addr) {
            self.hint = Some((error, true));
            return;
        }
        self.apply_server(addr);
        self.test_result = None;
        self.hint = Some((
            "已开始广播监控（设备标识仅本次运行生效，重启后重新扫描）。首次认证成功前不会触发关机。".into(),
            false,
        ));
    }

    /// 切换开机启动（任务计划程序）。失败时保持开关原状并给出提示。
    fn toggle_autostart(&mut self, checked: bool) {
        #[cfg(not(test))]
        let result = crate::autostart::set_enabled(checked);
        #[cfg(test)]
        let result: Result<(), String> = Ok(());
        match result {
            Ok(()) => {
                crate::log_info!("开机启动已设置为: {checked}");
                self.autostart = checked;
                // 托盘菜单的 √ 同步
                crate::tray::sync_autostart_checked(checked);
            }
            Err(err) => {
                crate::log_warn!("设置开机启动失败: {err}");
                self.hint = Some((format!("设置开机启动失败: {err}"), true));
            }
        }
    }
}

impl AppModel {
    pub fn tick(&mut self, now: Instant) {
        if self.snooze_until.is_some_and(|until| now >= until) {
            self.snooze_until = None;
            self.try_open_countdown();
        }
        if self
            .countdown
            .as_ref()
            .is_some_and(|timer| timer.remaining(now) == 0)
        {
            self.shutdown();
        }
    }
    pub fn snapshot(&self) -> crate::ui::Snapshot {
        crate::ui::Snapshot {
            input_revision: self.input_revision,
            status: self.status,
            target: self.saved_server.clone(),
            input: self.input.clone(),
            scanning: self.scanning,
            autostart: self.autostart,
            settings: self.settings,
            hint: self.hint.clone(),
            settings_hint: self.settings_hint.clone(),
            test_result: self.test_result.clone(),
            lost_detail: self.lost_detail.clone(),
            countdown_id: self.countdown_id,
            remaining: self
                .countdown
                .as_ref()
                .map(|timer| timer.remaining(Instant::now())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn model() -> (
        AppModel,
        futures::channel::mpsc::UnboundedReceiver<MonitorCommand>,
    ) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let model = AppModel::new(tx, Settings::default());
        assert!(matches!(rx.try_recv(), Ok(MonitorCommand::Scan)));
        (model, rx)
    }
    fn lost(model: &mut AppModel) {
        model.handle_event(AppEvent::HeartbeatLost {
            detail: "test loss".into(),
        });
    }
    #[test]
    fn recovery_cancels_countdown_and_stale_shutdown() {
        let (mut m, _rx) = model();
        lost(&mut m);
        assert!(m.countdown.is_some());
        m.handle_event(AppEvent::HeartbeatOk);
        m.tick(Instant::now() + Duration::from_secs(120));
        m.handle_event(AppEvent::ShutdownNow(m.countdown_id));
        assert!(m.countdown.is_none());
        assert_eq!(m.shutdowns, 0);
        assert_eq!(m.status, HeartStatus::Connected);
        let stale = AppEvent::ShutdownNow(m.countdown_id);
        lost(&mut m);
        m.handle_event(stale);
        assert!(m.countdown.is_some());
        assert_eq!(m.shutdowns, 0);
    }
    #[test]
    fn cancel_does_not_reopen_until_next_loss() {
        let (mut m, _rx) = model();
        lost(&mut m);
        m.handle_event(AppEvent::CountdownAction(CountdownChoice::Cancel));
        m.tick(Instant::now() + Duration::from_secs(120));
        assert!(m.countdown.is_none());
        assert_eq!(m.shutdowns, 0);
        m.handle_event(AppEvent::HeartbeatOk);
        lost(&mut m);
        assert!(m.countdown.is_some());
    }
    #[test]
    fn later_reopens_full_countdown_and_recovery_cancels_it() {
        let (mut m, _rx) = model();
        lost(&mut m);
        m.handle_event(AppEvent::CountdownAction(CountdownChoice::Later));
        assert!(m.countdown.is_none());
        let due = m.snooze_until.unwrap();
        m.tick(due - Duration::from_millis(1));
        assert!(m.countdown.is_none());
        m.tick(due);
        assert_eq!(m.snapshot().remaining, Some(60));
        m.handle_event(AppEvent::CountdownAction(CountdownChoice::Later));
        m.handle_event(AppEvent::HeartbeatOk);
        m.tick(Instant::now() + Duration::from_secs(120));
        assert!(m.countdown.is_none());
        assert_eq!(m.shutdowns, 0);
    }
    #[test]
    fn switching_target_cancels_old_countdown_and_snooze() {
        let (mut m, mut rx) = model();
        lost(&mut m);
        m.handle_event(AppEvent::CountdownAction(CountdownChoice::Later));
        m.handle_event(AppEvent::StartMonitoring("radio://123456".into()));
        assert!(matches!(
            rx.try_recv(),
            Ok(MonitorCommand::SetTarget(Some(_)))
        ));
        m.tick(Instant::now() + Duration::from_secs(120));
        assert!(m.countdown.is_none());
        assert!(m.snooze_until.is_none());
        assert_eq!(m.status, HeartStatus::Waiting);
    }
    #[test]
    fn old_results_cannot_arm_or_replace_a_reselected_target() {
        let (mut m, _rx) = model();
        for _ in 0..2 {
            m.handle_event(AppEvent::StartMonitoring("radio://123456".into()));
        }
        m.handle_event(AppEvent::ScanFinished(Ok(vec![crate::events::Device {
            name: "old".into(),
            addr: "radio://abcdef".into(),
        }])));
        m.handle_event(AppEvent::HeartbeatOk);
        m.handle_event(AppEvent::TargetApplied);
        m.handle_event(AppEvent::HeartbeatUnconfirmed { detail: "old".into() });
        lost(&mut m);
        m.tick(Instant::now() + Duration::from_secs(120));
        assert_eq!(m.shutdowns, 0);
        assert_eq!(m.saved_server.as_deref(), Some("radio://123456"));
        assert_eq!(m.status, HeartStatus::Waiting);
        m.handle_event(AppEvent::TargetApplied);
        m.handle_event(AppEvent::HeartbeatOk);
        assert_eq!(m.status, HeartStatus::Connected);
    }
    #[test]
    fn expiry_and_immediate_shutdown_are_once_only() {
        let (mut m, _rx) = model();
        lost(&mut m);
        m.tick(Instant::now() + Duration::from_secs(61));
        m.tick(Instant::now() + Duration::from_secs(62));
        m.handle_event(AppEvent::ShutdownNow(m.countdown_id));
        assert_eq!(m.shutdowns, 1);
        lost(&mut m);
        m.handle_event(AppEvent::ShutdownNow(m.countdown_id));
        assert_eq!(m.shutdowns, 2);
    }
    #[test]
    fn invalid_or_locked_settings_do_not_change_policy() {
        let (mut m, mut rx) = model();
        for invalid in ["", "0", "-1", "4294967296", "1.5"] {
            m.handle_event(AppEvent::SaveSettings(invalid.into(), "60".into()));
            assert!(m.settings_hint.as_ref().unwrap().1);
            assert_eq!(m.settings, Settings::default());
        }
        lost(&mut m);
        m.handle_event(AppEvent::SaveSettings("1".into(), "1".into()));
        assert_eq!(m.settings, Settings::default());
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn scan_and_manual_test_preserve_command_contract() {
        let (mut m, mut rx) = model();
        m.handle_event(AppEvent::ScanFinished(Ok(vec![crate::events::Device {
            name: "board".into(),
            addr: "radio://123456".into(),
        }])));
        assert_eq!(m.input, "radio://123456");
        assert_eq!(m.status, HeartStatus::Waiting);
        assert!(matches!(
            rx.try_recv(),
            Ok(MonitorCommand::SetTarget(Some(_)))
        ));
        m.handle_event(AppEvent::Test("radio://654321".into()));
        assert!(matches!(rx.try_recv(), Ok(MonitorCommand::Test(_))));
        assert_eq!(m.saved_server.as_deref(), Some("radio://123456"));
        m.handle_event(AppEvent::StartMonitoring("invalid".into()));
        assert!(m.hint.as_ref().unwrap().1);
        assert!(rx.try_recv().is_err());
        m.handle_event(AppEvent::WindowHidden);
        assert!(m.test_result.is_none());
    }
}
