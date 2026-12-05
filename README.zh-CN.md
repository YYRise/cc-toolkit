# cc-toolkit

[English](README.md) | 简体中文

`cck` 是给 Claude Code 用户的小工具集。第一个工具 `cck sessions` 用来浏览、搜索和删除 `/resume` 里列出的本地对话，Claude Code 自己没有提供这个命令。

> 非官方社区工具，与 Anthropic 无关。它读取 Claude Code 的本地数据文件，这些文件的格式属于内部实现，可能随版本变化。

## 功能

- **模糊搜索界面**：输入即可搜索标题、ID 和项目名；右侧预览栏显示光标所在会话的前几轮对话；Tab 多选，Enter 删除。
- **编号菜单**（`--menu`）：按编号或范围选择（`3 5 10-12`），`/关键词` 过滤，任何终端都能用。
- **所有项目一起看**（`--all-projects`）：按项目分组，最近活跃的项目排在前面，组标题显示项目的真实目录。
- **默认安全**：运行中的会话会标出来，并且不会被删除；每次删除前都列出清单并询问 `[y/N]`（默认"否"）；输出被管道接走时不会删除任何东西。
- **中英文界面**（包括 `--help`）：跟随系统语言，也可以用 `--lang` 切换。
- macOS 和 Linux 上都是单个自包含的二进制，没有运行时依赖。加载 150 个会话（1.6 GB 记录）不到 1 秒。

## 安装

**预编译二进制**（macOS / Linux，x86_64 / arm64）：从 [Releases](https://github.com/YYRise/cc-toolkit/releases) 下载对应平台的压缩包，然后把 `cck` 放到 `PATH` 里：

```sh
tar -xzf cck-*.tar.gz
mv cck ~/.local/bin/        # 或 /usr/local/bin
```

**从源码安装**（需要 Rust 1.91+）：

```sh
cargo install --git https://github.com/YYRise/cc-toolkit
```

## 用法

```sh
cck sessions            # 当前目录对应项目的会话（简写：cck s）
cck s -a                # 所有项目，按项目分组
cck s -m                # 用编号菜单代替模糊搜索界面
cck s -l                # 只打印列表就退出（输出不是终端时默认就是这样）
cck --lang en s         # 这次用英文界面（zh 或 en）
cck -v                  # 版本号
```

模糊搜索界面的按键：

| 按键 | 作用 |
|---|---|
| 直接输入 | 过滤 |
| ↑ ↓ | 移动 |
| Tab | 选中 / 取消选中（可多选） |
| Enter | 删除选中的会话；没有选中任何会话时，删除光标所在的那一个（会先确认） |
| Esc | 退出 |

编号菜单的输入：`3 5 7` 或 `10-15` 删除，`n` / `p` 翻页，`/关键词` 过滤，`/` 清除过滤，`q` 退出。

```
所有项目   共 152 个会话，33 个项目（按项目分组，最近活跃的项目在前）

  修改时间       大小  ID        标题
  ── ~/work/my-app · 39 个会话 ──
  12-05 15:48    2.3M  17e3cf9f  修复登录测试偶发失败  ● 运行中
  12-05 11:11    1.1M  cdb0bf1f  给 JSON 字段加约束
  ── ~/notes · 4 个会话 ──
  12-04 20:39    1.0M  3b892090  周报草稿
```

## 删除哪些数据

会话 `<id>` 所属项目存放在 `~/.claude/projects/<project>/` 下时，会删除：

| 路径 | 内容 |
|---|---|
| `projects/<project>/<id>.jsonl` | 对话记录 |
| `projects/<project>/<id>/` | 保存的工具输出和子代理记录 |
| `session-env/<id>` | 会话环境 |
| `file-history/<id>` | 用于回退编辑的文件快照 |
| `tasks/<id>` | 任务数据（如果有） |

删除后无法恢复。输入历史（`~/.claude/history.jsonl`）不受影响。

安全规则：
- 如果有存活的 Claude Code 进程正在使用某个会话，就跳过它。判断依据是 `~/.claude/sessions/<pid>.json`，真正删除前还会再查一次。
- 只接受直接位于 `projects/<project>/` 下、名字是会话 UUID 的文件。
- 软链接只删除链接本身，不会跟进去删除目标。

## 配置

| 环境变量 | 作用 |
|---|---|
| `CLAUDE_CONFIG_DIR` | Claude Code 数据目录（默认 `~/.claude`），与 Claude Code 自身一致 |
| `CCK_LANG` | 强制指定界面语言：`zh` 或 `en` |

命令行参数 `--lang zh|en` 优先于 `CCK_LANG`，只对当次运行有效。两者都没有设置时，依次读取 `LC_ALL`、`LC_MESSAGES`、`LANG` 来确定语言（macOS 上最后还会读系统语言列表）：以 `zh` 开头显示中文，其他情况显示英文。

## 兼容性

已在 macOS（arm64）和 Linux（Debian 12，arm64）上配合 Claude Code 2.1 测试。如果 Claude Code 更新后改变了数据格式，标题可能退回显示第一条消息；读不了的会话仍会列出来。发现问题欢迎提 issue。

## 规划

`cck` 计划逐步扩展成一组 Claude Code 工具，统一用 `cck <工具名>` 调用。欢迎提想法和 PR。

## 许可证

[MIT](LICENSE)
