# Backlog（已关闭存档）

已处理的 [`BACKLOG.md`](BACKLOG.md) 条目，按关闭时间平铺追加，不分档。每条一行：`- [x] <技术行 + 结论> → <round-NN | iteration-NN | 裁定不做 <日期>>`。只作台账查阅，不回头改。

- [x] Windows 上 `cargo clippy --workspace --all-targets` 编译不过（`ws-core` / `ws-daemon` 仅 Unix 测试与示例补 `#[cfg(unix)]`，并在 CI Windows job 补全 `--all-targets` 门禁）→ round-03（`6c74811`、`77b90ae`，2026-12-02）
- [x] 请求信封解码的临时内存随核数放大（先改 `02 § 1.5` 限制 `request` 信封顶层键数上限为 `32`，`ws-proto::wire::rpc` 在分配前拒绝超限信封并补边界单测）→ round-03（`95c36d7`，2026-12-02）
- [x] 撤销 ws 信任时是否连带取消该主控端在 Sunshine 里的配对（所有者裁定不取消配对：仅撤销 ws 信任与配置，不碰 Sunshine 配对）→ 裁定不做（2026-12-02）
- [x] `Topic::Displays` 在远端拔屏或删除主机时不发射 `DeltaOpKind::Remove`（`ws-agent` 维护每主机已发射显示键集合，在权威枚举缺项、禁用或删除主机时补发 `DeltaOpKind::Remove`，暂态枚举失败不误删）→ round-05（`2587ad9`，2026-12-03）
- [x] 端点保存缺少对表单基线的服务端校验（新增 `hosts.put_endpoints` 契约与端到端实现，探测前后双次核对打开表单时的 SPKI 与端点基线，探测使用显式绑定不提前登记，旧 agent 拒绝且 UI 不回退 `hosts.put`）→ round-05（2026-12-04）
