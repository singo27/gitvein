# GitHub Actions CI 失败问题记录（v0.2.0 / v0.3.0）

- **记录日期**：2026-12-25
- **排查方式**：`gh run view` / `gh run view --log-failed`
- **关联 CI 运行**：
  - **CI #6**（`main`，Commit `2b6f1ea` / `v0.3.0`）：[Run 51760474088](https://github.com/singo27/gitvein/actions/runs/51760474088)
  - **CI #5**（`main`，Commit `3eea2d1` / `v0.2.0`）：[Run 51734947603](https://github.com/singo27/gitvein/actions/runs/51734947603)

> **注意**：由于 CI #6 中 `ubuntu-22.04` 和 `windows-latest` 都在 `Run workspace unit tests` 阶段提前退出，后续的 `Run Clippy lints` 步骤尚未执行；且 CI #5 暴露的 Windows `gitvein-workspace` 失败在当前 `HEAD (2b6f1ea)` 中**仍未修复**，仅是被前置失败的 `gitvein-app` 测试掩盖。

---

## 问题总览

| # | 状态 | 来源 | 受影响 Job / 平台 | 问题摘要 | 类别 |
| :-: | :-: | --- | --- | --- | --- |
| 1 | 已修复（待 CI 验证） | CI #6 | `Test & Clippy (ubuntu-22.04)`（全平台竞态） | TCP IPC 错误 token 测试分两次写触发 `BrokenPipe` | 代码 / 测试竞态 |
| 2 | 已修复（待 CI 验证） | CI #6 | `Test & Clippy (windows-latest)`（亦影响 macOS） | `apply_cli_targets_to_startup` 未 canonicalize `first` 导致路径前缀不匹配 | 跨平台路径 Bug |
| 3 | 已修复（待 CI 验证） | CI #6 | `License & Advisory Audit (cargo-deny)` | `bans` 报内部 crate 缺少 `publish = false` 触发 `error[wildcard]` | Cargo 配置 |
| 4 | 已修复（待 CI 验证） | CI #6 | `License & Advisory Audit (cargo-deny)` | `advisories` 报直接依赖 `chrono` unmaintained（`RUSTSEC-2026-0543`） | 依赖审计 |
| 5 | 已修复（待 CI 验证） | CI #5（CI #6 被掩盖） | `Test & Clippy (windows-latest)` | Windows 下对已存在目录 `create_new` 返回 `PermissionDenied` 而非 `AlreadyExists` | Windows 兼容 Bug |
| 6 | 仅记录 | CI #6 | `Test & Clippy (macos-15)` | GitHub 托管 macOS arm64 Runner 资源不足导致 15m 排队失败 | 外部基础设施 |

---

## 详细分析与修复建议

### 1. TCP IPC 鉴权失败路径 `BrokenPipe` 竞态

- **触发 Job**：CI #6 — `Test & Clippy (ubuntu-22.04)`
- **失败用例**：`gitvein-app` → `ipc::tests::tcp_loopback_token_auth_forward_stale_recovery_and_raii_cleanup`
- **报错信息**：
  ```text
  thread 'ipc::tests::tcp_loopback_token_auth_forward_stale_recovery_and_raii_cleanup' panicked at crates/gitvein-app/src/ipc.rs:1440:60:
  write cmd: Os { code: 32, kind: BrokenPipe, message: "Broken pipe" }
  ```
- **涉及代码**：
  - `crates/gitvein-app/src/ipc.rs:1439-1440`（测试分两次写 `AUTH` 行和 JSON 命令）
  - `crates/gitvein-app/src/ipc.rs:1070-1073`（`handle_tcp_client` 校验失败后立刻回写 `unauthorized` 并关闭连接）
  - `crates/gitvein-app/src/ipc.rs:892-894`（生产代码 `send_with_lock` 同样分两次写）
- **根因**：
  客户端先写 `AUTH <wrong-token>\n`，再调用 `write_json_line` 写命令。服务端读完第一行即判定鉴权失败，立即发送错误响应并 `return` 关闭 socket；若服务端先于客户端第二次 `write` 关闭连接，客户端写入即触发 `EPIPE (BrokenPipe)`。
- **修复建议**：
  1. 在 `send_with_lock` 中将 `AUTH` 行与 JSON 命令合并为单个字节缓冲区一次 `write_all` + `flush`（或在写错误时先尝试读取服务端已发回的 `OpenResponse`）。
  2. 在测试用例中同样合并写入，或仅在写完错误 `AUTH` 后直接读取 `unauthorized` 响应（若保留第二行写入，则允许 `BrokenPipe` / `ConnectionReset`）。

---

### 2. `apply_cli_targets_to_startup` 路径未 canonicalize 导致 Windows（及 macOS）复用匹配失败

- **触发 Job**：CI #6 — `Test & Clippy (windows-latest)`
- **失败用例**：`gitvein-app` → `ipc::tests::startup_cli_targets_maps_dir_file_and_code_workspace`
- **报错信息**：
  ```text
  thread 'ipc::tests::startup_cli_targets_maps_dir_file_and_code_workspace' panicked at crates\gitvein-app\src\ipc.rs:1727:9:
  assertion `left == right` failed
    left: 2
   right: 1
  ```
- **涉及代码**：
  - `crates/gitvein-app/src/main.rs:145-178`（`apply_cli_targets_to_startup`）
  - `crates/gitvein-app/src/ipc.rs:1724-1727`（测试直接传入 `std::env::temp_dir()` 未 canonicalize 的路径）
- **根因**：
  `apply_cli_targets_to_startup` 将配置中保存的 root/code-workspace 路径做了 `std::fs::canonicalize`，却拿**未经 canonicalize** 的入参 `first` 直接做 `first.starts_with(&canon)` / `canon == *first` 比较。
  - 在 Windows 上，`std::env::temp_dir()` 为 `C:\Users\RUNNER~1\AppData\Local\Temp\...`，而 `fs::canonicalize` 返回 `\\?\C:\Users\runneradmin\AppData\Local\Temp\...`，两者前缀不匹配，导致误判为新 workspace。
  - 在 macOS 上，`/var/folders/...` 与 canonical 后的 `/private/var/folders/...` 也会出现同样问题。
- **修复建议**：
  在 `apply_cli_targets_to_startup` 中先对 `first` 执行 `let first_canon = std::fs::canonicalize(first).unwrap_or_else(|_| first.clone());`，并用 `first_canon` 与 `canon` 对比（同时确保 `.code-workspace` 与目录/文件分支行为一致）。

---

### 3. `cargo-deny` (`bans`) 报内部路径依赖 `error[wildcard]`

- **触发 Job**：CI #6 — `License & Advisory Audit (cargo-deny)`
- **报错信息**：
  ```text
  error[wildcard]: found 6 wildcard dependencies for crate 'gitvein-app'. allow-wildcard-paths is enabled, but does not apply to public crates as crates.io disallows path dependencies.
  ```
  同时命中 `gitvein-app`、`gitvein-git`、`gitvein-graph`、`gitvein-search`、`gitvein-ui`、`gitvein-workspace` 共 6 个内部 crate。
- **涉及文件**：
  - `deny.toml:51-52`（`wildcards = "deny"`，`allow-wildcard-paths = true`）
  - `Cargo.toml:13-30` 及 `crates/*/Cargo.toml`
- **根因**：
  工作区内部 crate 均未配置 `publish = false`，`cargo-deny` 默认按「可发布到 crates.io 的公开包」校验，因而 `allow-wildcard-paths = true` 不生效，所有未指定 `version` 的内部 `path` 依赖全部报错。
- **修复建议**：
  在根目录 `Cargo.toml` 的 `[workspace.package]` 添加 `publish = false`，并在各内部 crate（`crates/*/Cargo.toml`）的 `[package]` 中添加 `publish.workspace = true`（如需要也检查 `vendor/git-graph-core/Cargo.toml`）。

---

### 4. `cargo-deny` (`advisories`) 报 `chrono` unmaintained（`RUSTSEC-2026-0543`）

- **触发 Job**：CI #6 — `License & Advisory Audit (cargo-deny)`
- **报错信息**：
  ```text
  error[unmaintained]: chrono is unmaintained
    ID: RUSTSEC-2026-0543
    Advisory: https://rustsec.org/advisories/RUSTSEC-2026-0543
    chrono v0.4.46 -> gitvein-ui v0.3.0 -> gitvein-app v0.3.0
  ```
- **涉及文件**：
  - `deny.toml:20`（`unmaintained = "workspace"`）
  - `Cargo.toml:67`、`crates/gitvein-ui/Cargo.toml:8`
  - 实际代码使用点仅 3 处：
    1. `crates/gitvein-ui/src/settings/advanced.rs:7,170,805`（`Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)` 与测试里的 RFC3339 校验）
    2. `crates/gitvein-ui/src/git_graph/tag_popover.rs:4,31`（Unix 秒时间戳转本地时间格式化）
    3. `crates/gitvein-ui/src/git_graph/helpers.rs:5,108,138`（`format_timestamp`：相对时间与本地时间格式化）
- **修复建议（二选一）**：
  - **推荐方案**：将这 3 处替换为 `jiff`（依赖树中已因 `gix` 引入，零额外生态负担），并移除 `chrono` 依赖。
  - **临时方案**：在 `deny.toml` 的 `[advisories].ignore` 中添加 `{ id = "RUSTSEC-2026-0543", reason = "..." }`。

---

### 5. Windows 下 `create_file_safe` 与已存在目录冲突时未返回 `FsOpError::AlreadyExists`

- **触发 Job**：CI #5 — `Test & Clippy (windows-latest)`（**CI #6 仍存在，因 `gitvein-app` 先失败而被遮蔽**）
- **失败用例**：`gitvein-workspace` → `fs_ops::tests::create_file_and_dir_safe_with_collision_refusal`
- **报错信息**：
  ```text
  thread 'fs_ops::tests::create_file_and_dir_safe_with_collision_refusal' panicked at crates\gitvein-workspace\src\fs_ops.rs:674:9:
  assertion failed: matches!(create_file_safe(&root, "src", &roots), Err(FsOpError::AlreadyExists(_)))
  ```
  （注：在 `HEAD (2b6f1ea)` 中对应行号为 `crates/gitvein-workspace/src/fs_ops.rs:675-678`。）
- **涉及代码**：
  - `crates/gitvein-workspace/src/fs_ops.rs:377-385`（`create_file_safe`）
- **根因**：
  `OpenOptions::new().write(true).create_new(true).open(&target)` 在目标 `target` 已是**目录**时：
  - Unix 返回 `EEXIST`（`ErrorKind::AlreadyExists`）。
  - Windows 的 `CreateFileW` 返回 `ERROR_ACCESS_DENIED (5)`（`ErrorKind::PermissionDenied`），代码未覆盖该分支，导致返回 `FsOpError::Io(err)` 而非 `FsOpError::AlreadyExists(target)`。
- **修复建议**：
  在 `create_file_safe` 的错误分支中，当 `err.kind()` 为 `ErrorKind::PermissionDenied` 或 `ErrorKind::IsADirectory`，且 `fs::symlink_metadata(&target).is_ok()` 时，映射返回 `Err(FsOpError::AlreadyExists(target))`。

---

### 6. `Test & Clippy (macos-15)` Runner 排队分配失败（非代码问题）

- **触发 Job**：CI #6 — `Test & Clippy (macos-15)`
- **报错信息**：
  ```text
  Due to capacity constraints, jobs targeting macOS arm64 runners may experience longer queue times.
  The job was not acquired by Runner of type hosted even after multiple attempts
  ```
- **说明**：属于 GitHub Actions 托管 macOS arm64 runner 临时容量不足，无需改 workflow，修复上述问题重新触发 CI 即可（修复第 2 项对 macOS 同样必要）。

---

## 修复后的验证清单

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check --all-features
```

并在提交推送后确认 GitHub Actions `CI` 工作流的 `ubuntu-22.04`、`macos-15`、`windows-latest` 以及 `cargo-deny` 全部通过。
