[English](README.md) · 简体中文

# Wio Tracker L2_Pro 原生开发目标

启用面向 ESP32-S3 的 ESP-IDF 6.0.2，在仓库根目录导出示例并使用锁定的源码构建。

```sh
codecraft new --target esp-idf/wio-tracker-l2 --example wifi_scan --output projects/l2-scan
codecraft lock-project projects/l2-scan --toolchain
codecraft build-project projects/l2-scan
```

示例初始化 Wi-Fi STA，被动扫描一次，通过 USB Serial/JTAG 输出接入点数量并释放 STA。零是有效结果。示例使用 ESP-IDF 默认分区表，刷入会替换当前应用，也可能覆盖已有固件数据。运行 Meshtastic 固件的 L2_Pro 请参考[设备指南](../reference/meshtastic.md)。

`config_demo` 示例定期扫描 Wi-Fi。通过应用配置协议修改 `report_interval_s`，
重启后可验证扫描间隔。示例将测试用的字符串、密钥和整数保存在 NVS 中。
详见[配置协议](../../../docs/development/esp-application-configuration.md)。
