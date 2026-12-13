# 连接层验证记录

- [当前门槛决策](decision.md)：原生核心可进入实施，Web 与生产上线分别验收。
- [验证矩阵](matrix.md)与[跨端证据](g0-evidence.json)。
- [显式取消与后台释放](cancellation-fix.md)及[数据](cancellation-evidence.json)。
- [生命周期、性能和包体](lifecycle-performance.md)及[数据](lifecycle-performance.json)。
- [网络观测](network-check.md)、[exporter 与故障恢复](exporter-recovery.md)。
- [回归工具、版本和 FFI 补丁](../../../../tools/connectivity-validation/README.md)。

这些是历史观测及当前决策，不代表产品上线验收。JSON 保留运行当时的路径和版本；旧原始日志、构建目录及测试身份已清理。需要复验时使用工具 README 的新路径重新构建和生成临时身份。Safari 冻结/RSS 撤销记录及功耗未验证状态仍保留。
