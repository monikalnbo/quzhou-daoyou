# 分支 B：libpinyin 最小可行性探针（进行中）

分支：`feat/ime-probe-libpinyin`（从 main `0c11875` 切出，**不合并、不改 main**）

本文件随每一步真实 Actions run 更新；所有结论只来自真实 run。

## 步骤 1：自编 libpinyin 2.10.2

- workflow：`.github/workflows/ime-probe-libpinyin.yml`
- 内容：官方 release tarball `libpinyin-2.10.2.tar.gz`（固件包不含数据，用 release tarball），
  SHA-256 校验、`./configure --with-dbm=BerkeleyDB`、`make`、`make install`。
- run id：（待填）
