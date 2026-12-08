<p align="right"><strong>English</strong> · <a href="README.zh_CN.md">简体中文</a></p>

# esp-idf/reterminal-d1001

Device knowledge: [AGENTS.md](../AGENTS.md). Hardware facts stay in that entry and its sources.

From the repository root: `codecraft validate --target esp-idf/reterminal-d1001`.

Examples, native interface references and toolchain selection are in `target.json`. Build results and device observations are recorded separately.

Public BSP headers are in `bsp/include/`. Implementation is in `bsp/src/`. Each example has its own `bsp.cmake` and managed-dependency manifest. An exported project contains the interfaces and source closure that example selects.

## Target implementation

Device behavior, interface notes and example purpose are in the [Device implementation references](../AGENTS.md#implementation-references). This Target owns the buildable implementation, native interface bindings and build configuration for the current software stack.

`button_hello` logs edges of the GPIO 3 button over the USB Serial/JTAG console. Display, touch, camera, audio, storage, the ESP32-C6 and the optional Mini-PCIe slot are documented on the Device entry and are not registered native interfaces.

## Toolchain

`target.json` requires ESP-IDF 6.0.2 and esp32p4. Activate that SDK before building.

```bash
source ~/esp/esp-idf-v6.0.2/export.sh
codecraft validate --target esp-idf/reterminal-d1001
```

Exported applications use `codecraft build-project .`. The repository validation command does not replace an application lock check.
