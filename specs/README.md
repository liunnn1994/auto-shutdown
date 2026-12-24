# TLA+ 验证

在仓库根目录用 PowerShell 7 运行 `mise exec -- pwsh -NoProfile -File scripts/check-tla.ps1`。
若 Java 已在 PATH，直接运行 `./scripts/check-tla.ps1`。脚本将
[官方 TLC 1.8.0](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0)
缓存到 `target/tla/`，每次执行前核对 SHA-256。两套模型分别做广度优先的完整
可达状态搜索、死锁检查和时序检查，使用两个 worker、最多 2 GiB Java 堆。
两次都出现 `Model checking completed. No error has been found.` 且脚本退出码为 0 才通过。

## AutoShutdown

从已选目标、尚未认证开始。模型中的一次切换也可以是重选相同地址。
`sent` 代表已经请求系统关机。系统是否执行成功、UPS 续航和真实电源状态不在模型内。

| 代码 | 动作与检查 |
| --- | --- |
| [ESP8266.ino](../ESP8266/ESP8266.ino)、[radio.rs](../src/radio.rs) | Begin、Radio、PowerChange、Finish 描述挑战、入队、发布、丢包、掉电和重启。已在途的应答可以晚到，旧轮次、其他设备、无效应答不能刷新在线时间（FreshOnly）。 |
| [monitor.rs](../src/monitor.rs) | Configure 可在认证期间更新阈值。CorrectLoss 检查只有已认证且本轮失败、达到当前阈值才进入失联。 |
| [app.rs](../src/app.rs)、[events.rs](../src/events.rs) | Switch 立即清理旧界面状态。Apply 重置监控并在旧结果之后发送确认。Deliver 按 FIFO 取事件，所有切换确认收齐前忽略旧结果。SessionSafe 检查未认证及切换期间的保护。 |
| [main.rs](../src/main.rs)、[countdown.rs](../src/countdown.rs) | Tick 前先处理已入队的监控结果。Choice 与到期可按不同顺序发生。Deadline、OnceOnly、NoReopen、RecoveryClears 检查到期、立即关机、取消、恢复和每次失联最多一次请求。 |
| [ui.rs](../src/ui.rs)、[app.rs](../src/app.rs) | Press 和 Dispatch 分开模拟“立即关机”的点击和处理。最多保留一次待处理点击，原倒计时结束后标为过期，StaleIgnored 检查它不能关闭新弹窗或发出关机请求。 |

弱公平假设要求持续可执行的切换确认、扫描、扫描结束、事件分发和时钟推进最终执行。
不假设无线包一定送达。三个活性条件分别检查以下行为。

- **Outage** 已认证后持续无有效应答，目标稳定、本次没有被取消且用户最终停止干预，最终发出关机请求。
- **Healthy** 设备持续通电、目标稳定且之后每轮都收到有效应答，最终恢复在线。
- **Reminder** 稍后提醒最终重新打开倒计时，或被恢复、切换解除。

[配置](AutoShutdown.cfg) 最多允许 2 次待确认切换和 3 条排队事件，队列满时暂停发起新一轮。
失联阈值用 1、2 两档，最后成功距今的步数在 2 饱和，稍后与倒计时分别为 1、2 步。
步数表示边界顺序，不对应固定秒数。扫描可以在任意阶段失败。重复、延迟与乱序按
本轮最终看到的帧分类。认证有效性是输入假设，协议字节和标签校验由 Rust 向量测试覆盖。
不模拟 Wi-Fi 驱动、设备发现列表、操作系统将输入交给按钮回调之前的延迟或密码学计算。

## RadioGuard

按 [radio_guard.h](../ESP8266/radio_guard.h) 和固件主循环单独建模。
[配置](RadioGuard.cfg) 将 8 槽队列、8 个令牌和 64 条发布记录缩小为 2、2、2。
3 个有效随机数可触发历史淘汰，另有 1 个无效请求，首次拒绝后保留到重启。
每步补一个令牌，发布间隔和重放窗口分别为 2、7 步。无效格式在入队前已排除。

- Bounds、NoOverwrite 检查容量、队列去重、扣减令牌和不覆盖待处理请求。
- Publication、FailedPublish 检查只有合法队首请求满足间隔且未命中有效历史时才能记录发布。任一 IE 更新失败不写成功记录。历史淘汰、过期或复位后允许再次处理。
- Drains 要求在弱公平调度下每个排队请求最终离开队列，包括被复位清除的情况。它不保证每个请求都能收到应答。

这两个有限模型分别验证协议交互和固件内部规则。它们不直接执行 Rust 或 C++，
也不覆盖生产容量下的所有交错、32 位毫秒回绕、射频时序和硬件故障。变更实现时需同步模型与回归测试。

## 排查反例

脚本遇到首个失败会以非零状态退出。查看日志中的性质名和从初始状态开始的动作序列。
安全性反例重点比较最后一步前后的变量，活性反例检查循环起点及公平性假设。
先核对对应代码，在实现测试中复现真实缺陷，再修复并重跑。临时增大 cfg 上界会增加状态空间。
