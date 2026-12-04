# 更新日志

## v0.19.rc-1（2026-12-04，预发布）

首个挂载到 GitHub Releases 的版本。

- 三端分离：游客端 / 商家端 / 总端，外加支持端；配置集中在总端，用户端与商家端免设置
- DDD 三层（domain / application / infrastructure）以动态库形式与四个 exe 配套分发
- Windows 构建由 GitHub Actions 完成，分发包为四文件夹结构（visitor / merchant / server / support），任一文件夹可独立拷走运行
- 本版本起仓库采用商业许可协议（见 LICENSE）：个人非商业使用免费，禁止修改与再分发，商业使用须授权
