#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""《三小妖上岗》控制层（Python，标准库实现，无第三方依赖）。

职责（交付要求第 3 条）：
  * 模型调用：OpenAI 兼容的 /v1/chat/completions；
  * 路由：按 model / alias / 来源 id 选模型来源，支持全局默认；
  * 限流：每个来源的并发上限、排队上限、失败冷却、超时、重试；
  * 统计：调用次数 / 成功 / 失败 / 按来源 / 最近调用；
  * 配置：读 / 整批改 / JSON 导入导出（非法输入一律整批拒绝，生效值不变）；
  * 审计：谁在什么时候改了什么（不记录密钥明文）；
  * 反向代理：其余 /v1/*、/api/* 原样转给本机 Rust 后台，保持「三端各跑各的、也能互相连」。

通信方式：本地 HTTP（默认 127.0.0.1:8650）。选它而不是 stdin/stdout，是因为
  Rust 后台要并发调用、还要能被 curl / 浏览器直接验；HTTP 也方便做健康检查。

启动：
  python main.py                      # 用同目录 config.json（没有就生成）
  python main.py --port 8651          # 临时换端口
  python main.py --selftest           # CI 自检：临时端口起服 → /healthz → 退出码
打包：GitHub Actions 里用 PyInstaller --onefile 产 `sanguai-control.exe`。

配置文件位置：**始终在控制层程序自己所在的目录**（config.json，权限 0600）。
PyInstaller 单文件版也一样——它虽然运行时会解压到系统临时目录，但配置不会写进
那里（否则进程一退出配置和 token 就没了），而是写回用户点击的那个可执行文件旁边。
"""

import argparse
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

VERSION = "0.5.16"
DEFAULT_PORT = 8650
DEFAULT_RUST = "http://127.0.0.1:8642"
DEFAULT_APP_TOKEN = "sanguai-demo"

# Windows 控制台默认代码页（cp1252 / cp936）编码不了中文日志，会把「自检通过」变成
# UnicodeEncodeError 直接退出。这里把标准输出切到 UTF-8 且不因编码失败中断；
# 老版本 Python / 被重定向时 reconfigure 不存在也无妨。
for _stream in (sys.stdout, sys.stderr):
    try:
        _stream.reconfigure(encoding="utf-8", errors="replace")
    except (AttributeError, ValueError):
        pass

def app_dir():
    """控制层程序自己所在的目录（配置就落在它旁边）。

    不能用常量 HERE：PyInstaller --onefile 会把程序解压到 /tmp/_MEI*（Windows 是
    %TEMP%\\_MEI*），此时 __file__ 指向那个临时目录，进程退出就被删掉，配置和
    管理 token 跟着一起没。frozen 时 sys.executable 才是用户真正点击的那份程序。
    """
    if getattr(sys, "frozen", False):
        return os.path.dirname(os.path.abspath(sys.executable))
    return os.path.dirname(os.path.abspath(__file__))


HERE = app_dir()
# 配置（含各模型源的 api_key 与管理 token）固定写在程序同目录，不落临时目录。
CONFIG_PATH = os.path.join(HERE, "config.json")

# 默认配置：不含任何密钥；key 一律留空，由后台 / 配置文件填。
DEFAULT_CONFIG = {
    "listen_host": "127.0.0.1",
    "port": DEFAULT_PORT,
    "rust_base": DEFAULT_RUST,
    "app_token": DEFAULT_APP_TOKEN,
    # 本控制层自己的管理 token（改配置要带 X-Control-Token；启动时随机生成并写回 config.json）
    "control_token": "",
    "sources": [
        {
            "id": "default",
            "name": "默认模型源",
            "base_url": "https://api.openai.com/v1",
            "api_key": "",
            "model": "gpt-4o-mini",
            "alias": "GPT-4o mini",
            "multiplier": 1.0,
            "concurrency": 4,
            "queue_limit": 8,
            "timeout_ms": 25000,
            "retries": 1,
            "cooldown_ms": 30000,
            "enabled": True,
        }
    ],
    "routing": {"default_source": "default", "monsters": {}},
    "personas": [],
}


def now_ms():
    return int(time.time() * 1000)


def mask_key(key):
    """打码：sk-****1234；太短就全遮。"""
    key = key or ""
    if len(key) < 8:
        return "****"
    return f"{key[:3]}****{key[-4:]}"


def normalize_id(raw):
    return "-".join(str(raw or "").strip().lower().split())


class State:
    """进程内唯一的可变状态：配置、统计、审计、来源并发表。"""

    def __init__(self, cfg):
        self.lock = threading.RLock()
        self.cond = threading.Condition(self.lock)
        self.cfg = cfg
        self.started = time.time()
        self.stats = {
            "total": 0,
            "ok": 0,
            "failed": 0,
            "rejected": 0,
            "by_source": {},
            "last": None,
        }
        self.audit = []
        self.inflight = {}
        self.waiting = {}
        self.last_fail_ms = {}
        self.pool = None
        self.start_pool()

    # ---- 配置校验 ----
    def validate(self, cfg):
        if not isinstance(cfg, dict):
            raise BadRequest("配置必须是 JSON 对象")
        sources = cfg.get("sources")
        if not isinstance(sources, list) or not sources:
            raise BadRequest("sources 必须是非空数组")
        seen = set()
        for s in sources:
            sid = normalize_id(s.get("id"))
            if not sid:
                raise BadRequest("来源 id 不能为空")
            if sid in seen:
                raise BadRequest(f"来源 id 重复：{sid}")
            seen.add(sid)
            base = str(s.get("base_url") or "")
            if not (base.startswith("http://") or base.startswith("https://")):
                raise BadRequest(f"来源 {sid} 的 base_url 必须以 http(s):// 开头")
            if not str(s.get("model") or "").strip():
                raise BadRequest(f"来源 {sid} 的模型名不能为空")
            conc = int(s.get("concurrency", 1) or 0)
            if conc < 1 or conc > 128:
                raise BadRequest(f"来源 {sid} 的并发上限必须在 1..128")
            timeout = int(s.get("timeout_ms", 0) or 0)
            if timeout < 1000 or timeout > 300000:
                raise BadRequest(f"来源 {sid} 的超时必须在 1000..300000 毫秒")
            if int(s.get("retries", 0) or 0) > 10:
                raise BadRequest(f"来源 {sid} 的重试次数不能超过 10")
        routing = cfg.get("routing") or {}
        default = routing.get("default_source") or ""
        if default and default not in seen:
            raise BadRequest(f"全局默认来源不存在：{default}")
        for mid, sid in (routing.get("monsters") or {}).items():
            if sid and sid not in seen:
                raise BadRequest(f"小妖 {mid} 指向的来源不存在：{sid}")

    def apply(self, new_cfg, actor, action, detail):
        """先校验、再整体替换：校验失败时线上配置一点不动。"""
        self.validate(new_cfg)
        # 管理 token 由控制层自己持有，不跟整批配置走：GET /config 返回的是打码后的
        # "****"，界面把它原样 PUT 回来时不能把线上 token 覆盖掉，否则重启后 load_config
        # 发现 token 是 "****"/空，会另生成一个，用户之前记的 token 就全失效了。
        # 首次启动（无 token）时允许调用方指定。
        if not (self.cfg.get("control_token") or ""):
            new_cfg["control_token"] = new_cfg.get("control_token") or os.urandom(12).hex()
        else:
            new_cfg["control_token"] = self.cfg["control_token"]
        with self.lock:
            self.cfg = new_cfg
            self._audit(actor, action, "config", detail)
            self.start_pool()
        self.save()

    def save(self):
        """原子写 + 收紧权限：配置文件里有 api_key 和 control_token，不能让同机
        其他用户读到。先写 0600 的 .tmp，再 os.replace 换上去（替换保留权限）。"""
        try:
            with self.lock:
                data = json.dumps(self.cfg, ensure_ascii=False, indent=2)
            tmp = CONFIG_PATH + ".tmp"
            fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                f.write(data)
                f.flush()
                os.fsync(f.fileno())
            os.replace(tmp, CONFIG_PATH)
            if hasattr(os, "chmod"):
                os.chmod(CONFIG_PATH, 0o600)
        except OSError as e:
            log(f"配置写盘失败（内存里已生效）：{e}")

    def _audit(self, actor, action, target, detail):
        self.audit.append(
            {
                "seq": len(self.audit) + 1,
                "at_ms": now_ms(),
                "actor": actor or "unknown",
                "action": action,
                "target": target,
                "detail": detail,
            }
        )
        self.audit = self.audit[-500:]

    def audit_entry(self, actor, action, target, detail):
        with self.lock:
            self._audit(actor, action, target, detail)

    # ---- 来源与统计 ----
    def enabled_sources(self):
        with self.lock:
            return [s for s in self.cfg["sources"] if s.get("enabled", True)]

    def source_for(self, wanted, monster):
        """按 小妖路由 → 请求 model(=id/alias/模型名) → 全局默认 的顺序解析。"""
        sources = self.enabled_sources()
        by_id = {s["id"]: s for s in sources}
        with self.lock:
            routing = self.cfg.get("routing") or {}
            mid = routing.get("monsters", {}).get(monster or "")
            if mid and mid in by_id:
                return by_id[mid]
            default_id = routing.get("default_source")
        wanted = (wanted or "").strip()
        if wanted and wanted in by_id:
            return by_id[wanted]
        for s in sources:
            if wanted and wanted in (s.get("alias"), s.get("model"), s.get("name")):
                return s
        if default_id and default_id in by_id:
            return by_id[default_id]
        return sources[0] if sources else None

    def acquire(self, sid, src):
        """并发满时先排队（受 queue_limit 约束），排不到就明确拒绝。"""
        conc = int(src.get("concurrency", 1) or 1)
        deadline = time.time() + max(1.0, int(src.get("timeout_ms", 25000)) / 1000.0)
        with self.cond:
            if now_ms() - self.last_fail_ms.get(sid, 0) < int(src.get("cooldown_ms", 0) or 0):
                return "cooldown"
            if self.inflight.get(sid, 0) >= conc:
                if self.waiting.get(sid, 0) >= int(src.get("queue_limit", 0) or 0):
                    return "busy"
                self.waiting[sid] = self.waiting.get(sid, 0) + 1
                try:
                    while self.inflight.get(sid, 0) >= conc:
                        remain = deadline - time.time()
                        if remain <= 0:
                            return "busy"
                        self.cond.wait(remain)
                finally:
                    self.waiting[sid] = max(0, self.waiting.get(sid, 0) - 1)
            self.inflight[sid] = self.inflight.get(sid, 0) + 1
            return None

    def release(self, sid, ok):
        with self.cond:
            self.inflight[sid] = max(0, self.inflight.get(sid, 0) - 1)
            if not ok:
                self.last_fail_ms[sid] = now_ms()
            self.cond.notify_all()

    def note(self, src_id, model, ok, ms, note, monster):
        with self.lock:
            self.stats["total"] += 1
            self.stats["ok" if ok else "failed"] += 1
            self.stats["by_source"][src_id] = self.stats["by_source"].get(src_id, 0) + 1
            self.stats["last"] = {
                "at_ms": now_ms(),
                "monster": monster or "-",
                "source_id": src_id,
                "model": model,
                "ok": ok,
                "ms": ms,
                "note": note,
                "via": "control-layer",
            }

    def start_pool(self):
        with self.lock:
            total = sum(int(s.get("concurrency", 1) or 1) for s in self.cfg["sources"])
        self.pool = ThreadPoolExecutor(max_workers=max(4, min(64, total)), thread_name_prefix="llm")


class BadRequest(Exception):
    def __init__(self, message, status=400):
        super().__init__(message)
        self.message = message
        self.status = status


def log(msg):
    print(f"[control-layer] {msg}", flush=True)


def call_openai(src, system, user, timeout_ms):
    url = src["base_url"].rstrip("/") + "/chat/completions"
    body = json.dumps(
        {
            "model": src["model"],
            "messages": [
                {"role": "system", "content": system or ""},
                {"role": "user", "content": user or ""},
            ],
            "temperature": 0.7,
        }
    ).encode("utf-8")
    req = urllib.request.Request(url, data=body, method="POST")
    req.add_header("Content-Type", "application/json")
    if src.get("api_key"):
        req.add_header("Authorization", "Bearer " + src["api_key"])
    with urllib.request.urlopen(req, timeout=max(1.0, timeout_ms / 1000.0)) as resp:
        payload = json.loads(resp.read().decode("utf-8", "replace"))
    try:
        text = payload["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError):
        raise RuntimeError("响应里没有 choices[0].message.content")
    text = (text or "").strip()
    if not text:
        raise RuntimeError("模型返回了空回答")
    return text


def complete(state, model, system, user, monster):
    """路由 + 限流 + 重试 + 统计，返回 (status, payload)。"""
    src = state.source_for(model, monster)
    if src is None:
        state.stats["rejected"] += 1
        return 503, {"error": {"message": "没有可用的模型来源（全部停用或未配置）"}}
    sid = src["id"]
    reason = state.acquire(sid, src)
    if reason:
        state.stats["rejected"] += 1
        msg = "处于失败冷却" if reason == "cooldown" else "并发已满（可调大并发或排队上限）"
        return 429, {"error": {"message": f"来源 {sid} {msg}", "source_id": sid}}
    started = time.time()
    last_err = ""
    ok = False
    try:
        for attempt in range(int(src.get("retries", 0) or 0) + 1):
            try:
                text = call_openai(src, system, user, int(src.get("timeout_ms", 25000)))
                ok = True
                return 200, {
                    "id": f"chatcmpl-{int(started * 1000)}",
                    "object": "chat.completion",
                    "created": int(started),
                    "model": src.get("alias") or src["model"],
                    "choices": [
                        {"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}
                    ],
                    "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
                    "_route": {"source_id": sid, "attempt": attempt + 1, "via": "control-layer"},
                }
            except Exception as e:  # noqa: BLE001 —— 网络/HTTP/解析错误都按一次失败处理
                last_err = str(e)
        return 502, {"error": {"message": f"来源 {sid} 调用失败：{last_err}", "source_id": sid}}
    finally:
        ms = int((time.time() - started) * 1000)
        state.release(sid, ok)
        state.note(sid, src["model"], ok, ms, last_err if not ok else "ok", monster)


class Handler(BaseHTTPRequestHandler):
    state: State = None  # 由 serve() 注入
    rust_base = DEFAULT_RUST
    app_token = DEFAULT_APP_TOKEN

    # 默认日志会打每个请求；只保留错误，避免刷屏。
    def log_message(self, fmt, *args):
        pass

    # ---------- 基础工具 ----------
    def _send(self, status, payload, content_type="application/json; charset=utf-8"):
        if isinstance(payload, (dict, list)):
            body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        else:
            body = str(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            self.wfile.write(body)
        except BrokenPipeError:
            pass

    def _err(self, status, message):
        self._send(status, {"code": status * 100, "message": message, "data": None})

    def _read_json(self, limit=1 << 20):
        length = int(self.headers.get("Content-Length") or 0)
        if length <= 0:
            return {}
        raw = self.rfile.read(min(length, limit))
        try:
            return json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as e:
            raise BadRequest(f"请求体不是合法 JSON：{e}")

    def _token(self):
        return (self.headers.get("X-Control-Token") or "").strip()

    def _require_admin(self):
        if self._token() != (self.state.cfg.get("control_token") or ""):
            raise BadRequest("需要控制层管理 token（X-Control-Token）", 401)
        return "control-admin"

    def _actor(self):
        return (self.headers.get("X-Actor") or "control-admin").strip()[:64]

    # ---------- 路由 ----------
    def do_GET(self):
        self._dispatch("GET")

    def do_POST(self):
        self._dispatch("POST")

    def do_PUT(self):
        self._dispatch("PUT")

    def do_DELETE(self):
        self._dispatch("DELETE")

    def _dispatch(self, method):
        path = self.path.split("?", 1)[0].rstrip("/") or "/"
        try:
            if path == "/healthz":
                return self.healthz()
            if path == "/info":
                return self.info()
            if path == "/stats" and method == "GET":
                return self._send(200, self.state.stats)
            if path == "/audit" and method == "GET":
                self._require_admin()
                return self._send(200, {"entries": self.state.audit[-200:]})
            if path == "/config" and method == "GET":
                self._require_admin()
                return self._send(200, self.masked_config())
            if path == "/config" and method == "PUT":
                actor = self._require_admin()
                body = self._read_json()
                self.state.apply(body, self._actor() or actor, "config.save", "整批替换模型来源 / 路由")
                return self._send(200, {"message": "已保存并生效", "config": self.masked_config()})
            if path == "/config/import" and method == "POST":
                self._require_admin()
                body = self._read_json()
                raw = body.get("json")
                if not isinstance(raw, str):
                    raise BadRequest("需要 {json: \"...\"} 字段")
                try:
                    new_cfg = json.loads(raw)
                except json.JSONDecodeError as e:
                    raise BadRequest(f"导入内容不是合法 JSON：{e}")
                self.state.apply(new_cfg, self._actor(), "config.import", "从 JSON 导入")
                return self._send(200, {"message": "导入成功", "config": self.masked_config()})
            if path == "/v1/chat/completions" and method == "POST":
                return self.chat()
            # 其余全部反向代理给本机 Rust 后台（/v1 /api /healthz 都在那边）
            return self.proxy(method)
        except BadRequest as e:
            return self._err(e.status, f"{e.message}（生效配置未改动）" if "import" in path or path == "/config" else e.message)
        except Exception as e:  # noqa: BLE001
            log(f"处理 {method} {path} 出错：{e}")
            return self._err(500, f"控制层内部错误：{e}")

    # ---------- 具体端点 ----------
    def healthz(self):
        rust_ok = False
        try:
            with urllib.request.urlopen(self.rust_base + "/healthz", timeout=0.6) as r:
                rust_ok = r.status == 200
        except Exception:  # noqa: BLE001
            rust_ok = False
        self._send(
            200,
            {
                "status": "ok",
                "service": "sanguai-control",
                "version": VERSION,
                "uptime_s": int(time.time() - self.state.started),
                "rust_reachable": rust_ok,
                "rust_base": self.rust_base,
                "sources_enabled": len(self.state.enabled_sources()),
            },
        )

    def info(self):
        cfg = self.state.cfg
        self._send(
            200,
            {
                "service": "sanguai-control",
                "version": VERSION,
                "listen": f"{cfg.get('listen_host')}:{cfg.get('port')}",
                "rust_base": cfg.get("rust_base"),
                "sources": [self.mask_source(s) for s in cfg.get("sources", [])],
                "routing": cfg.get("routing", {}),
                "stats": self.state.stats,
            },
        )

    def masked_config(self):
        cfg = json.loads(json.dumps(self.state.cfg))
        cfg["sources"] = [self.mask_source(s) for s in cfg.get("sources", [])]
        cfg["control_token"] = "****"
        return cfg

    @staticmethod
    def mask_source(s):
        out = dict(s)
        out["api_key"] = mask_key(s.get("api_key"))
        return out

    def chat(self):
        body = self._read_json()
        messages = body.get("messages")
        if not isinstance(messages, list) or not messages:
            raise BadRequest("messages 必须是非空数组")
        system = ""
        user = ""
        for m in messages:
            role = (m or {}).get("role")
            content = (m or {}).get("content")
            if role == "system":
                system = content or ""
            elif role == "user":
                user = content or ""
        if not user:
            raise BadRequest("messages 里没有 user 内容")
        monster = (body.get("metadata") or {}).get("monster") or body.get("user") or ""
        status, payload = complete(self.state, body.get("model"), system, user, monster)
        self._send(status, payload)

    # ---------- 反向代理 ----------
    def proxy(self, method):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length > 0 else None
        url = self.rust_base.rstrip("/") + self.path
        req = urllib.request.Request(url, data=body, method=method)
        for h in ("Content-Type", "X-App-Token", "X-Admin-Token", "X-Support-Token", "Authorization"):
            v = self.headers.get(h)
            if v:
                req.add_header(h, v)
        if not req.has_header("X-App-Token"):
            req.add_header("X-App-Token", self.app_token)
        try:
            with urllib.request.urlopen(req, timeout=30) as r:
                data = r.read()
                self.send_response(r.status)
                self.send_header("Content-Type", r.headers.get("Content-Type", "application/json"))
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        except urllib.error.HTTPError as e:
            data = e.read()
            self.send_response(e.code)
            self.send_header("Content-Type", e.headers.get("Content-Type", "application/json"))
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
        except Exception as e:  # noqa: BLE001
            self._err(502, f"转给本机后台失败（后台未启动？）：{e}")


def load_config(path):
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    if os.path.exists(path):
        with open(path, "r", encoding="utf-8") as f:
            user = json.load(f)
        for k, v in user.items():
            cfg[k] = v
    if not cfg.get("control_token"):
        cfg["control_token"] = os.urandom(12).hex()
    return cfg


def serve(cfg, port, selftest=False):
    state = State(cfg)
    Handler.state = state
    Handler.rust_base = cfg.get("rust_base", DEFAULT_RUST)
    Handler.app_token = cfg.get("app_token", DEFAULT_APP_TOKEN)
    try:
        httpd = ThreadingHTTPServer((cfg.get("listen_host", "127.0.0.1"), port), Handler)
    except OSError as e:
        log(f"端口 {port} 起不来：{e}")
        log("处理办法：关掉占用该端口的进程，或 `python main.py --port 8651` 换端口；")
        log("如果只是想用 Rust 后台，可在后台「集中端点」里把控制层关掉。")
        return 3
    state.cfg["port"] = port
    if not selftest:
        state.save()
        log(f"控制层已启动：http://{cfg.get('listen_host', '127.0.0.1')}:{port}")
        log(f"管理 token：{state.cfg['control_token']}（已写进 {CONFIG_PATH}）")
        log(f"反向代理目标：{Handler.rust_base}")
    try:
        httpd.serve_forever()
    except KeyboardInterrupt:
        log("收到 Ctrl+C，正在退出")
    finally:
        httpd.server_close()
        state.pool.shutdown(wait=False)
    return 0


def selftest():
    """CI 自检：不依赖外部网络、不依赖 Rust 后台，起服 → 打 /healthz → 退出。"""
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    cfg["control_token"] = "selftest"
    cfg["sources"][0]["base_url"] = "http://127.0.0.1:9"
    state = State(cfg)
    Handler.state = state
    Handler.rust_base = "http://127.0.0.1:9"  # 故意打不通：healthz 仍要 200
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = httpd.server_address[1]
    t = threading.Thread(target=httpd.serve_forever, daemon=True)
    t.start()
    try:
        # Windows 上刚起线程时偶发 connect/read 超时（tag v0.5.15 的 CI 就栽在这里）。
        # 自检是「确认这个进程起得来」，不是测网络，所以给端口最多 10 秒就绪时间，
        # 每次单发 5 秒超时、失败重试，避免把 runner 抖动当成代码缺陷。
        last = None
        for attempt in range(10):
            try:
                with urllib.request.urlopen(
                    f"http://127.0.0.1:{port}/healthz", timeout=5
                ) as r:
                    body = json.loads(r.read().decode("utf-8"))
                status = r.status
                break
            except (TimeoutError, urllib.error.URLError, ConnectionError) as e:  # noqa: BLE001
                last = e
                time.sleep(0.5 + 0.5 * attempt)
        else:
            raise AssertionError(f"healthz 10 次重试仍失败：{last}")
        assert status == 200, status
        assert body["status"] == "ok", body
        assert body["rust_reachable"] is False, body
        # 非法配置：必须 400 且生效值不变
        before = json.dumps(state.cfg, sort_keys=True)
        try:
            state.apply({"sources": []}, "test", "config.save", "坏配置")
            raise AssertionError("空 sources 应该被拒绝")
        except BadRequest:
            pass
        after = json.dumps(state.cfg, sort_keys=True)
        assert before == after, "非法配置改动了生效配置"
        # 打码
        assert mask_key("sk-1234567890abcd").endswith("abcd")
        log("SELFTEST OK：healthz / 非法配置拒绝 / 密钥打码 全部通过")
        return 0
    finally:
        httpd.shutdown()
        httpd.server_close()


def main(argv=None):
    global CONFIG_PATH
    ap = argparse.ArgumentParser(description="三小妖上岗 · Python 控制层")
    ap.add_argument("--host", default=None)
    ap.add_argument("--port", type=int, default=None)
    ap.add_argument("--config", default=CONFIG_PATH)
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--print-token", action="store_true")
    args = ap.parse_args(argv)
    if args.selftest:
        return selftest()
    CONFIG_PATH = os.path.abspath(args.config)
    cfg = load_config(args.config)
    if args.host:
        cfg["listen_host"] = args.host
    port = args.port or int(cfg.get("port") or DEFAULT_PORT)
    if args.print_token:
        print(cfg.get("control_token", ""))
        return 0
    try:
        return serve(cfg, port)
    except KeyboardInterrupt:
        return 0


if __name__ == "__main__":
    sys.exit(main())
