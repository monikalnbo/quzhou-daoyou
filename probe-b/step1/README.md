# Step 1：libpinyin 2.10.2 官方数据版能否在 Linux 上自己编出来

本步只做一件事：从 release tarball（含模型数据）用 autotools 编译、安装，并列出装出来的
`.so` 与数据文件清单。Rust 调用放 step 2。
