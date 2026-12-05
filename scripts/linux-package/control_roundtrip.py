#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""控制层配置持久化往返验证（CI 用，也用真二进制自证）。

做什么：
  1. 把待测二进制拷到一个干净目录里，起服；
  2. 用管理 token 改一个模型源（PUT /config）；
  3. `kill -9` 模拟用户直接关窗口；
  4. 断言：config.json 在二进制同目录、权限 0600、不在 /tmp/_MEI*；
  5. 重启，断言配置与 token 都还在。

用法：
  python3 scripts/linux-package/control_roundtrip.py --bin <控制层可执行文件>
"""

import argparse
import json
import os
import shutil
import shlex
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

MARKER_MODEL = "ci-roundtrip-model"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


def call(port, token, path, method="GET", body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(
        f"http://127.0.0.1:{port}{path}",
        method=method,
        data=data,
        headers={"Content-Type": "application/json", "X-Control-Token": token},
    )
    with urllib.request.urlopen(req, timeout=5) as r:
        return json.load(r)


def start(bin_path, cfg, port, with_config=True):
    log = open(os.path.join(os.path.dirname(bin_path), f"ctrl-{port}.log"), "w")
    argv = [bin_path]
    if with_config:
        argv += ["--config", cfg]
    argv += ["--port", str(port)]
    p = subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT)
    deadline = time.time() + 30
    while time.time() < deadline:
        if p.poll() is not None:
            log.close()
            with open(log.name) as f:
                print(f.read())
            raise SystemExit(f"控制层没起来（退出码 {p.returncode}）")
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/healthz", timeout=0.5)
            return p, log
        except Exception:
            time.sleep(0.2)
    raise SystemExit("控制层 30 秒内没起来")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", required=True, help="控制层可执行文件（源码版或 PyInstaller 单文件版）")
    args = ap.parse_args()

    work = tempfile.mkdtemp(prefix="ctrl-rt-")
    bin_path = os.path.join(work, "sanguai-control")
    shutil.copy2(args.bin, bin_path)
    os.chmod(bin_path, 0o755)
    cfg = os.path.join(work, "config.json")
    port = free_port()

    p1, log1 = start(bin_path, cfg, port)
    token = json.load(open(cfg, encoding="utf-8"))["control_token"]
    print(f"第一轮：token={token[:6]}... 配置文件={cfg}")
    body = call(port, token, "/config")
    body["sources"][0]["model"] = MARKER_MODEL
    print("PUT /config ->", call(port, token, "/config", "PUT", body)["message"])

    # 模拟用户直接关窗口：SIGKILL，不给清理机会。
    p1.send_signal(signal.SIGKILL)
    p1.wait()
    log1.close()

    assert os.path.isfile(cfg), f"配置没落在二进制同目录：{cfg}"
    mode = oct(os.stat(cfg).st_mode & 0o777)
    print(f"config.json 权限：{mode}")
    assert mode == "0o600", f"配置权限应为 600，实际 {mode}"
    assert os.path.dirname(cfg) == work, "配置路径不在预期目录"
    stray = [d for d in os.listdir("/tmp") if d.startswith("_MEI")
             and os.path.exists(os.path.join("/tmp", d, "config.json"))]
    assert not stray, f"配置仍写进了临时目录：{stray}"

    p2, log2 = start(bin_path, cfg, port)
    token2 = json.load(open(cfg, encoding="utf-8"))["control_token"]
    model = call(port, token2, "/config")["sources"][0]["model"]
    info = call(port, token2, "/info")
    print(f"第二轮：服务={info['service']} 模型={model} token 不变={token == token2}")
    p2.send_signal(signal.SIGKILL)
    p2.wait()
    log2.close()

    assert token2 == token, "重启后 token 变了"
    assert model == MARKER_MODEL, "重启后配置丢了"
    print("CONTROL-ROUNDTRIP OK：配置在二进制同目录、0600、kill -9 重启后配置与 token 都在")

    # 第二件事：不传 --config 时，配置也必须默认落在二进制同目录。
    # PyInstaller 单文件版会先解压到 /tmp/_MEI*，__file__ 指向临时目录，
    # 所以这里专门验证 frozen 程序认的是 sys.executable 所在目录。
    d = tempfile.mkdtemp(prefix="ctrl-default-")
    b = os.path.join(d, "sanguai-control")
    shutil.copy2(args.bin, b)
    os.chmod(b, 0o755)
    p3, log3 = start(b, os.path.join(d, "config.json"), free_port(), with_config=False)
    default_cfg = os.path.join(d, "config.json")
    assert os.path.isfile(default_cfg), f"不传 --config 时配置没落在二进制同目录：{d}"
    p3.send_signal(signal.SIGKILL)
    p3.wait()
    log3.close()
    print(f"DEFAULT-PATH OK：不传 --config 时配置落在 {default_cfg}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
