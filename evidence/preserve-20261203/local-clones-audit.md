# 本机克隆对 33abecd 的可取回性审计

生成时间(UTC): 2026-12-02T19:47:13Z

## /root/p2repo
- git cat-file -t 33abecd => commit
- HEAD: phase2/gui-polish @ a3586939d7eda4dccdc3d5d9e47b9a264289d3b9
- origin: /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
- 分支:
    * phase2/gui-polish                         a358693 [origin/phase2/gui-polish: ahead 21] 文档：并入数据层复核对契约文档的 4 处修正（仅 md）
      phase2/gui-polish-docs                    a358693 文档：并入数据层复核对契约文档的 4 处修正（仅 md）
      remotes/origin/HEAD                       -> origin/phase2/gui-polish
      remotes/origin/main                       910e3ed 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
      remotes/origin/phase1/audit-and-gap-fixes b8ccb80 合并 main 的 afd9456：补入三只小妖动画视频
      remotes/origin/phase2/db-layer            ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
      remotes/origin/phase2/db-layer-evidence   ab0727f C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      remotes/origin/phase2/db-merged-verify    d4a9a76 复核报告：契约文档 4 处问题标记为已修复，补字段名实测依据
      remotes/origin/phase2/gui-polish          1c56774 阶段 2-4：对齐数据层契约（ee12733），补三只小妖播放/切换/降级截图
- 含 33abecd 的分支: * phase2/gui-polish   phase2/gui-polish-docs   remotes/origin/phase2/db-merged-verify 

## /root/p2repo2/repo
- git cat-file -t 33abecd => commit
- HEAD: phase2/gui-polish @ 8c215ba5baae1a9bd11025487c9e78a9808d864f
- origin: https://github.com/monikalnbo/quzhou-daoyou.git
- 分支:
    * phase2/gui-polish                8c215ba [origin/phase2/gui-polish] 证据：02/03 重拍去掉悬停残留，同步日志与说明
      remotes/origin/phase2/gui-polish 8c215ba 证据：02/03 重拍去掉悬停残留，同步日志与说明
- 含 33abecd 的分支: * phase2/gui-polish   remotes/origin/phase2/gui-polish 

## /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
- git cat-file -t 33abecd => commit
- HEAD: phase2/db-layer @ ee12733bacedc72d8be8ac83d4086cdabae4266e
- origin: https://github.com/monikalnbo/quzhou-daoyou.git
- 分支:
      main                             910e3ed [origin/main: behind 1] 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
      phase1/audit-and-gap-fixes       b8ccb80 合并 main 的 afd9456：补入三只小妖动画视频
    * phase2/db-layer                  ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
      phase2/db-layer-evidence         ab0727f C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      phase2/db-merged-verify          d4a9a76 复核报告：契约文档 4 处问题标记为已修复，补字段名实测依据
      phase2/gui-polish                1c56774 [origin/main: ahead 6] 阶段 2-4：对齐数据层契约（ee12733），补三只小妖播放/切换/降级截图
      remotes/origin/HEAD              -> origin/main
      remotes/origin/main              afd9456 补三小妖动画视频 assets/videos/{dujiao,baibu,yaguai}.mp4
      remotes/origin/phase2/gui-polish 33abecd 收口：末端 run 46934879314 产物清单留档与报告定稿
- 含 33abecd 的分支:   phase2/db-merged-verify   remotes/origin/phase2/gui-polish 

## /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/merged-verify-clone
- git cat-file -t 33abecd => commit
- HEAD: phase2/db-merged-verify @ d4a9a76b09e5f08adaebc8bae66f1daac9f2399e
- origin: /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
- 分支:
      phase2/db-layer                           ee12733 [origin/phase2/db-layer] 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
    * phase2/db-merged-verify                   d4a9a76 [origin/phase2/gui-polish: ahead 4] 复核报告：契约文档 4 处问题标记为已修复，补字段名实测依据
      remotes/origin/HEAD                       -> origin/phase2/db-layer
      remotes/origin/main                       afd9456 补三小妖动画视频 assets/videos/{dujiao,baibu,yaguai}.mp4
      remotes/origin/phase1/audit-and-gap-fixes b8ccb80 合并 main 的 afd9456：补入三只小妖动画视频
      remotes/origin/phase2/db-layer            ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
      remotes/origin/phase2/db-layer-evidence   ab0727f C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      remotes/origin/phase2/db-merged-verify    d4a9a76 复核报告：契约文档 4 处问题标记为已修复，补字段名实测依据
      remotes/origin/phase2/gui-polish          33abecd 收口：末端 run 46934879314 产物清单留档与报告定稿
- 含 33abecd 的分支: * phase2/db-merged-verify   remotes/origin/phase2/db-merged-verify   remotes/origin/phase2/gui-polish 

## /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/integration-r2
- git cat-file -t 33abecd => commit
- HEAD: phase2/integration-r2 @ acad2b5c7ee94a0489a3ea6409f71091a3b4efc9
- origin: https://github.com/monikalnbo/quzhou-daoyou.git
- 分支:
    * phase2/integration-r2                        acad2b5 集成：并入 phase2/db-merged-verify（d4a9a76）的复核报告与证据
      remotes/localrepo/main                       910e3ed 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
      remotes/localrepo/phase1/audit-and-gap-fixes b8ccb80 合并 main 的 afd9456：补入三只小妖动画视频
      remotes/localrepo/phase2/db-layer            ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
      remotes/localrepo/phase2/db-layer-evidence   ab0727f C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      remotes/localrepo/phase2/db-merged-verify    d4a9a76 复核报告：契约文档 4 处问题标记为已修复，补字段名实测依据
      remotes/localrepo/phase2/gui-polish          1c56774 阶段 2-4：对齐数据层契约（ee12733），补三只小妖播放/切换/降级截图
      remotes/origin/main                          afd9456 补三小妖动画视频 assets/videos/{dujiao,baibu,yaguai}.mp4
      remotes/origin/phase2/gui-polish             8c215ba 证据：02/03 重拍去掉悬停残留，同步日志与说明
      remotes/origin/phase2/gui-polish-docs        a358693 文档：并入数据层复核对契约文档的 4 处修正（仅 md）
      remotes/origin/phase2/integration-r2         acad2b5 集成：并入 phase2/db-merged-verify（d4a9a76）的复核报告与证据
- 含 33abecd 的分支: * phase2/integration-r2   remotes/localrepo/phase2/db-merged-verify   remotes/origin/phase2/gui-polish   remotes/origin/phase2/gui-polish-docs   remotes/origin/phase2/integration-r2 

## /root/work/qzhou
- git cat-file -t 33abecd => fatal: Not a valid object name 33abecd
- HEAD: main @ 910e3ed108aedf621b692d879b6115c7e1befb29
- origin: https://github.com/monikalnbo/quzhou-daoyou.git
- 分支:
    * main                910e3ed [origin/main] 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
      remotes/origin/HEAD -> origin/main
      remotes/origin/main 910e3ed 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
- 含 33abecd 的分支: 

## /root/work/db-phase2
- git cat-file -t 33abecd => fatal: Not a valid object name 33abecd
- HEAD: phase2/db-layer @ ab0727f4aa729271bf3db43be0b0b2849d812a12
- origin: /root/.hermes-web-ui/.ekko/workspace/default/person-main-33fab48d-ec43-4520-b077-7b00c81e173d/repo
- 分支:
    * phase2/db-layer                           ab0727f [origin/phase2/db-layer: ahead 3] C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      remotes/origin/HEAD                       -> origin/phase2/db-layer
      remotes/origin/main                       910e3ed 三端分离 + DDD 分层重构：游客端/商家端/后台三个独立程序，HTTP API + Tailscale 组网互联
      remotes/origin/phase1/audit-and-gap-fixes b8ccb80 合并 main 的 afd9456：补入三只小妖动画视频
      remotes/origin/phase2/db-layer            ee12733 数据层落地：会话/咨询/设备/店铺标识与周报聚合（阶段 2）
      remotes/origin/phase2/db-layer-evidence   ab0727f C 段：真实数据实测记录（咨询增长 3→4、三类聚合、兼容不重复计数）
      remotes/origin/phase2/gui-polish          a7d57a1 阶段 2-3：真实播放截图、构建输出、资源清单与交付报告
- 含 33abecd 的分支: 

