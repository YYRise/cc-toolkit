"""Build a fake HOME with made-up Claude Code sessions for the cck demo GIF.

Usage: python3 -I gen_demo.py en|zh HOME_DIR

Same data as the README sample (`cck s -a -l`): 11 sessions in 4 projects, 31.3M.
Running sessions need live pids, so record.py registers those itself.
"""
import json
import os
import sys
from datetime import datetime, timedelta

K = 1024
M = K * K

# The dates below are laid out as of this moment; the generator shifts them so it is "now",
# which keeps the cleanup marks (5 and 3 days left) the same whenever the demo is re-recorded.
RECORDED_AT = datetime(2026, 12, 14, 12, 30)

# Git branch recorded on the lines of each project's sessions (none for "notes").
BRANCHES = {"code/shop-api": "feat/idempotency", "code/web-console": "main", "code/cck": "feat/filters"}

# id, project (under HOME), modified, size in bytes, en title, zh title, messages
# (role, en, zh), favorite
SESSIONS = [
    ("6513270e-269e-4d37-b2a7-4de452e6b438", "code/shop-api", "2026-12-07 11:27", 409 * K + 300,
     "Idempotent order API", "订单接口加幂等键", [
         ("user", "The order API sometimes charges twice. Add idempotency keys",
          "下单接口偶尔重复扣款，帮我加幂等键"),
         ("assistant",
          "Double charges come from client retries after timeouts. Send an Idempotency-Key header; "
          "the server stores the key and response in Redis with SETNX for 24 hours and replays the "
          "first response on a repeat.",
          "重复扣款来自客户端超时重试。方案：请求头带 Idempotency-Key，服务端用 Redis SETNX 记录键和响应，"
          "24 小时过期；同一个键再次请求时直接返回第一次的结果。"),
         ("user", "What if the key repeats with a different body?", "键冲突但请求体不同怎么办"),
         ("assistant",
          "Return 422 and log digests of both bodies, so a client bug shows up instead of getting "
          "the old response.",
          "返回 422，并在日志里记下两个请求体的摘要，让客户端的错误暴露出来，而不是拿到旧的响应。"),
     ], False),
    ("d23f0824-7c1a-4e5b-9f3d-2a8b6c4e1f70", "code/shop-api", "2026-12-07 10:04", int(2.6 * M),
     "Debug Redis lock timeouts", "Redis 分布式锁超时排查", [
         ("user", "Stock is oversold now and then. The lock is a Redis SET NX PX.",
          "库存扣减偶发超卖，锁用的是 SET NX PX"),
         ("assistant",
          "The lock expires after 3 s but slow queries hold it longer, so a second request gets in. "
          "Renew the lease while working and check the token before releasing.",
          "锁的过期时间 3 秒，但慢查询会让持锁超过 3 秒，锁提前释放，第二个请求就进来了。"
          "干活时续期，释放前校验令牌。"),
     ], False),
    ("9531985d-5d9d-49f8-9818-e811892f902b", "code/shop-api", "2026-12-07 06:39", int(14.2 * M),
     "Verify payment webhook signatures", "支付回调签名校验", [
         ("user", "Payment webhooks must be verified so they cannot be forged",
          "支付回调要校验签名，防止伪造"),
         ("assistant",
          "Verify the signature with the provider's public key, then check amount, order id and "
          "timestamp (within 5 minutes). Handle repeats idempotently and acknowledge duplicates.",
          "按渠道文档用平台公钥验签，再校验金额、订单号和时间戳（5 分钟内）；同一回调要幂等处理，"
          "重复通知直接返回成功。"),
     ], True),
    ("36f675cc-2b9e-4f1a-8c3d-5e7f9a1b3c5d", "code/shop-api", "2026-12-06 10:39", 921 * K + 300,
     "Build errors after Go 1.27 upgrade", "升级 Go 1.27 后编译报错", [
         ("user", "go vet reports loopvar after upgrading to Go 1.27",
          "升级 Go 1.27 后 go vet 报 loopvar"),
         ("assistant",
          "Since 1.22 each iteration has its own loop variable, so the old copies (v := v) are no "
          "longer needed. Remove them and the warning goes away.",
          "1.22 起循环变量每轮独立，旧代码里的 v := v 可以删掉，告警就没了。"),
     ], False),
    ("6b0d549b-8f2c-4d6e-a1b3-c5d7e9f1a3b5", "code/web-console", "2026-12-07 10:59", int(1.3 * M),
     "Server-side pagination for tables", "表格改成服务端分页", [
         ("user", "The order list is huge. Switch to server-side pagination",
          "订单列表数据太多，改成服务端分页"),
         ("assistant",
          "Add page and page_size to the API and return total; the table asks for one page at a time "
          "and keeps filters in the query string.",
          "接口加 page、page_size，返回 total；表格每次只请求一页，筛选条件放进查询参数。"),
     ], False),
    ("8d116ece-1738-47d9-bd9c-172411e20b8f", "code/web-console", "2026-12-06 23:39", 307 * K + 300,
     "Dark theme colors", "暗色主题配色", [
         ("user", "Add a dark theme to the console", "控制台加一个暗色主题"),
         ("assistant",
          "Define colors as CSS variables and let the dark theme override only the variables; charts "
          "get their own palette for contrast on dark backgrounds.",
          "用 CSS 变量定义颜色，暗色主题只覆盖变量；图表颜色单独一套，保证在深色背景上的对比度。"),
     ], False),
    ("90c192cf-4e6a-4b8c-9d1e-f3a5b7c9d1e3", "code/web-console", "2026-12-05 11:19", int(6.8 * M),
     "Localize the login page", "登录页多语言", [
         ("user", "Let the login page switch between Chinese and English", "登录页支持中英文切换"),
         ("assistant",
          "Move the copy into i18n resource files, default to the browser language and remember the "
          "choice in localStorage.",
          "文案抽到 i18n 资源文件，按浏览器语言默认，用户选择后记在 localStorage。"),
     ], False),
    ("0cb1e29c-5a7b-4c9d-8e1f-a3b5c7d9e1f3", "code/cck", "2026-12-07 10:39", int(3.9 * M),
     "Wrap lines in the skim preview", "skim 预览窗口自动换行", [
         ("user", "Long messages are cut off in the preview pane", "预览里长消息被截断了"),
         ("assistant",
          "Add wrap to preview_window: right:50%:wrap, so long lines wrap instead of running off "
          "the edge.",
          "给 preview_window 加上 wrap：right:50%:wrap，长行就会折行显示。"),
     ], False),
    ("8e81973e-9b1d-4f3a-b5c7-d9e1f3a5b7c9", "code/cck", "2026-11-19 00:19", 614 * K + 300,
     "Shell completions with clap", "clap 生成 shell 补全", [
         ("user", "Generate shell completions for cck", "给 cck 生成 shell 补全"),
         ("assistant",
          "Use clap_complete to print completions for bash, zsh and fish from the same command "
          "definition.",
          "用 clap_complete 按同一份命令定义输出 bash、zsh 和 fish 的补全脚本。"),
     ], False),
    ("a170b338-3926-4059-b28c-105d1fb17c23", "notes", "2026-12-07 08:19", 204 * K + 300,
     "Notes on threshold signatures", "门限签名学习笔记", [
         ("user", "Summarize the key points of FROST threshold signatures",
          "帮我整理 FROST 门限签名的要点"),
         ("assistant",
          "FROST signs in two rounds: commit to nonces, then produce signature shares that "
          "aggregate into a plain Schnorr signature. Fewer rounds than GG18 and no range proofs.",
          "FROST 两轮签名：第一轮各方提交随机数承诺，第二轮生成签名分片，聚合后就是标准 Schnorr 签名。"
          "比 GG18 轮数少，也不需要零知识范围证明。"),
     ], True),
    ("0fd630f1-2c4e-4a6b-8d9f-b1c3d5e7f9a1", "notes", "2026-11-17 11:59", 102 * K + 300,
     "Weekly report draft", "周报草稿", [
         ("user", "Draft this week's report from the commits", "根据提交记录写本周周报"),
         ("assistant",
          "Done: idempotent orders, server-side pagination and webhook signature checks. Next: lock "
          "lease renewal and the dark theme.",
          "本周完成：订单幂等、服务端分页、回调验签。下周：锁续期和暗色主题。"),
     ], False),
]


def line(obj):
    return (json.dumps(obj, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def main():
    lang, home = sys.argv[1], os.path.abspath(sys.argv[2])
    zh = lang == "zh"
    if os.path.exists(home):
        sys.exit(f"{home} exists; use a new directory")
    claude = os.path.join(home, ".claude")
    favorites = []
    for sid, project, modified, size, title_en, title_zh, messages, favorite in SESSIONS:
        cwd = os.path.join(home, project)
        os.makedirs(cwd, exist_ok=True)
        pdir = os.path.join(claude, "projects", cwd.replace("/", "-").replace(".", "-"))
        os.makedirs(pdir, exist_ok=True)
        branch = {"gitBranch": BRANCHES[project]} if project in BRANCHES else {}
        body = b""
        for role, en, zh_text in messages:
            text = zh_text if zh else en
            content = text if role == "user" else [{"type": "text", "text": text}]
            body += line({"type": role, "cwd": cwd, "sessionId": sid, **branch,
                          "message": {"role": role, "content": content}})
        title = line({"type": "ai-title", "aiTitle": title_zh if zh else title_en, "sessionId": sid})
        # Tool output makes up the rest of the transcript, as in real sessions; the
        # preview and the full-text search skip it.
        shell = {"type": "user", "cwd": cwd, "sessionId": sid, **branch, "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "toolu_demo", "content": ""}]}}
        pad = size - len(body) - len(title) - len(line(shell))
        assert pad > 0, (sid, pad)
        shell["message"]["content"][0]["content"] = "x" * pad
        data = body + line(shell) + title
        assert len(data) == size, (sid, len(data), size)
        path = os.path.join(pdir, sid + ".jsonl")
        with open(path, "wb") as f:
            f.write(data)
        ago = RECORDED_AT - datetime.strptime(modified, "%Y-%m-%d %H:%M")
        t = (datetime.now() - ago).timestamp()
        os.utime(path, (t, t))
        if favorite:
            favorites.append(sid)
    fav_dir = os.path.join(home, ".local", "share", "cck")
    os.makedirs(fav_dir)
    with open(os.path.join(fav_dir, "favorites.json"), "w") as f:
        json.dump({"version": 1, "sessions": sorted(favorites)}, f)
    os.makedirs(os.path.join(claude, "sessions"))
    print(home)


if __name__ == "__main__":
    main()
