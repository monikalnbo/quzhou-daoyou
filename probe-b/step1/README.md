# 步骤 1：libpinyin 2.10.2（官方含数据 tarball）在 Ubuntu 22.04 自编

只做一件事：拉官方 release tarball、校验 SHA-256、autotools 编译安装（BerkeleyDB 后端），
列出装出来的 `libpinyin.so*` 与 `share/libpinyin/data` 清单，并跑 `Makefile check` 里自带的
词级用例不要；Rust 调用在 step2。

真实 run 结论见 `docs/ime-probe-libpinyin.md` 报告。
