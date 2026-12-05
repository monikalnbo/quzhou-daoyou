《三小妖上岗》Linux 版 —— 使用说明
====================================

这个包在 ubuntu-22.04 上构建（glibc 2.35），解压即可用，不需要装 Rust。
控制层是打包好的单文件程序，也不需要装 Python。

系统要求：glibc ≥ 2.35。Ubuntu 22.04 / 24.04、Debian 12 及更新系统都满足；
更老的系统（如 Ubuntu 20.04 = glibc 2.31）跑不起来，会提示 GLIBC 版本不够。


一、解压和运行
--------------

1. 解压：
     tar -xzf SanXiaoYao-Linux.tar.gz
     cd SanXiaoYao-Linux

2. 给执行权限（从 tar.gz 解出来通常已经带了，保险起见跑一下）：
     chmod +x start.sh server/sanguai-server visitor/sanguai-visitor \
              merchant/sanguai-merchant support/sanguai-support \
              control_layer/sanguai-control

3. 先自检，确认这个包在当前机器上能跑：
     ./start.sh --check

   它会做四件事，全过才算好：四个可执行文件没有缺失的共享库、控制层自检、
   真起一次后台并探 /healthz、最后打印 PKG-CHECK OK。

4. 正式启动：
     ./start.sh                  # 后台 + 控制层一起起（8642 / 8650）
     ./start.sh server           # 只起后台（无界面，适合服务器）
     ./start.sh visitor          # 游客端界面（需要图形环境）
     ./start.sh merchant         # 商家端界面（需要图形环境）
     ./start.sh support          # 客服端界面（需要图形环境）

   默认端口：
     Rust 后台     8642   （SANGUAI_PORT 可改）
     Python 控制层 8650   （SANGUAI_CONTROL_PORT 可改）

   后台探活：   curl http://127.0.0.1:8642/healthz
   控制层探活： curl http://127.0.0.1:8650/healthz

5. 如果你在纯命令行 / 远程服务器上用，只跑 `./start.sh server` 就够了；
   三个界面端（visitor / merchant / support）需要桌面环境（X11 或 Wayland）。


二、包里有啥
------------

  server/          Rust 后台（sanguai-server）+ 它要的 .so
  visitor/         游客端界面（sanguai-visitor）+ .so
  merchant/        商家端界面（sanguai-merchant）+ .so
  support/         客服端界面（sanguai-support）+ .so
  control_layer/   Python 控制层（sanguai-control，单文件；以及源码 main.py）
  start.sh         启动 / 自检脚本
  README.txt       本文件

每个子目录里的可执行文件和它用到的 .so 放在同一层，靠 rpath 相对路径加载，
所以整目录拷到别的机器、别的路径都能直接跑。


三、常见问题
------------

1. 端口被占
   现象：启动打印「端口已被占用：0.0.0.0:8642 已经有程序在监听」。
   处理：换个端口起，例如
           SANGUAI_PORT=8643 ./start.sh server
           SANGUAI_CONTROL_PORT=8651 ./start.sh
   或者先找出占用者：  ss -lntp | grep 8642

2. 权限不足
   现象：`bash: ./start.sh: Permission denied` 或 `无法执行二进制文件`。
   处理：
     chmod +x start.sh server/sanguai-server control_layer/sanguai-control
   如果整个目录是从 U 盘 / Windows 共享盘拷过来的，先 cp 到本地磁盘，
   因为挂载点可能不允许执行（noexec）。

3. 提示缺共享库（libx11 / libxkbcommon / libGL 之类）
   界面端依赖系统图形库，Ubuntu / Debian 上装一下：
     sudo apt-get install -y libx11-6 libxcb1 libxkbcommon0 \
                             libwayland-client0 libgl1 libxcursor1 libxrandr2 libxi6
   跑 `./start.sh --check` 会直接列出缺哪个库。

4. 中文显示成方块
   Linux 上需要装中文字体：
     sudo apt-get install -y fonts-noto-cjk

5. 控制层起不来
   `./start.sh` 会先试 control_layer/sanguai-control；不行再退回系统 python3；
   都没有时会打印提示。控制层只是「模型调用 / 路由 / 限流」那一层，它没起来
   不影响后台聊天（后台有本地兜底回复）。


四、停止
--------

  ./start.sh 是前台运行的，按 Ctrl+C 即可退出；后台会自己收尾。
