# pdf-structure-rs

`pdf-structure` 将电子 PDF 和扫描件中的正文与表格提取为 Markdown 或带页面坐标的 JSON。PDFium 读取原生文字层，Table Transformer 识别表格结构，PP-OCR 识别扫描件文字。处理在本机完成，无需 Python 或远端推理服务。

## 安装

安装脚本从 GitHub Release 下载对应平台的压缩包，并用 `SHA256SUMS` 校验。发布 `v0.1.0` 后可通过以下方式安装。

### Agent Skill

```sh
npx skills add HarryWang29/pdf-structure-rs
```

Skill 入口会复用指定或兼容的 `pdf-structure` 可执行文件，需要时下载该 Skill 固定版本的程序与运行库。使用方式见 [Skill](skills/pdf-structure/SKILL.md)。

### 独立 CLI

macOS 与 Linux

```sh
curl -fsSL https://raw.githubusercontent.com/HarryWang29/pdf-structure-rs/main/install.sh | sh
```

Windows PowerShell

```powershell
Invoke-WebRequest -UseBasicParsing https://raw.githubusercontent.com/HarryWang29/pdf-structure-rs/main/install.ps1 -OutFile install.ps1
.\install.ps1
```

支持 macOS 与 Linux 的 arm64、x86_64，以及 Windows 的 x86_64。程序入口默认放在 `~/.local/bin`，可用 `INSTALL_DIR` 修改。把该目录加入 `PATH` 后可直接运行 `pdf-structure`。

### 从源码构建

```sh
cargo build --locked --release
./target/release/pdf-structure --help
```

最低 Rust 版本为 1.88。`pdfium-render` 使用 0.8.37 和 PDFium 7543 API。`ort` 固定为 2.0.0-rc.10（ONNX Runtime 1.22），其 CPU 预编译包覆盖全部五个目标，包括 Intel macOS。较新的 `ort` RC 未提供 Intel macOS 预编译包。macOS 发布任务使用 `macos-15` 和 `macos-15-intel`。 [ort-sys 预编译清单](https://docs.rs/crate/ort-sys/2.0.0-rc.10/source/dist.txt) · [GitHub Actions runner 清单](https://github.com/actions/runner-images#available-images)

Linux 从源码构建时，`ort-sys` 的运行库下载依赖系统 OpenSSL 开发包。命令运行时用 Rustls 下载 PDFium 与模型。

## 用法

```sh
pdf-structure info report.pdf --json
pdf-structure extract report.pdf --pages 1-5,8 -f md -o output/report.md
pdf-structure extract scan.pdf --fast -f json --pretty -o output/scan.json
pdf-structure extract report.pdf --text-source layer --no-tables
pdf-structure models path
pdf-structure models check --all
pdf-structure models pull
```

| 命令或参数 | 行为 |
| --- | --- |
| `info <pdf> [--json]` | 探查页数、尺寸、旋转角度、非空白原生字符数及文字层可用性。 |
| `extract <pdf>` | 提取选定页面的正文与表格。 |
| `--pages 1-5,8` | 页码从 1 开始，按原文顺序去重。默认处理所有页面。 |
| `-f, --format md\|json` | 输出格式，默认 `md`。 |
| `-o, --output <path>` | 写入文件，自动创建父目录，并在标准输出返回一行 JSON 摘要。 |
| `--text-source auto\|layer\|ocr` | 默认 `auto`，优先使用未旋转页面的原生文字层，缺少可用字符时切换 OCR。`layer` 只提取原生文字，`ocr` 始终识别位图。 |
| `--fast` | OCR 使用 PP-OCRv5 mobile。默认使用 v5-server。 |
| `--no-tables` | 关闭表格检测，按行提取全部文字。 |
| `--table-threshold <n>` | 表格检测和结构置信度阈值，范围 0 至 1，默认 0.5。无框线表可尝试 0.3。 |
| `--dpi <n>` | 位图渲染分辨率，默认 200。 |
| `--no-box` | 省略 JSON 中的 `bbox`。 |
| `--pretty` | 缩进 JSON 提取结果。 |
| `--models-dir <dir>` | 指定模型目录，优先于环境变量。 |
| `models path` | 打印模型目录。 |
| `models check [--all]` | 检查本地文件的字节数与 SHA-256。存在缺失或损坏时退出码为 1。 |
| `models pull [--all]` | 下载缺失或校验失败的模型文件。 |

未指定 `-o` 时，标准输出为完整提取结果。指定 `-o` 时，摘要包含 `file_name`、`output_path`、`format`、`total_pages`、`processed_pages`、`table_count`、`line_count`、`char_count` 和 `cost_ms`。日志和下载提示写到标准错误。

未设置 `RUST_LOG` 时，本工具输出 `INFO` 及以上级别日志，依赖库输出 `WARN` 及以上级别日志。可用 `RUST_LOG=ort=info` 查看 ONNX Runtime 的 `INFO` 日志。

多页 PDF 的 Markdown 为每个所选页输出 `## Page <页码>` 标题，空页也保留标题。

JSON 结果按 `pages` 和 `blocks` 组织。坐标原点为页面左上角，`bbox` 的 `x1`、`y1`、`x2`、`y2` 归一化到 `[0, 1]`。表格的 `cells` 是按行排列的二维数组，合并单元格的左上位置记录 `row_span` 和 `col_span`，被覆盖的位置为 `null`。

## 处理流程

![PDF 提取流程](assets/architecture.svg)

`info` 只打开 PDF 和检查文字层。`extract` 逐页选择文字来源，在需要 OCR 或表格检测时才渲染位图。同一页的 OCR 和表格检测共享位图。

## 缓存

- 模型默认存于 `~/.cache/pdf-structure/models/v1`。可使用 `PDF_STRUCTURE_CACHE_DIR` 修改缓存根目录，或使用 `PDF_STRUCTURE_MODELS_DIR` 单独覆盖模型目录。
- 每个模型文件在使用前检查字节数和 SHA-256。下载先写入 `.part`，校验完成后原子移入缓存。设置 `HF_ENDPOINT` 可指定 Hugging Face 端点。默认先访问 `huggingface.co`，请求失败时尝试 `hf-mirror.com`。字典来自 PaddleOCR，并提供独立镜像。
- `models pull` 与 `models check` 的核心集包含两套表格模型及其配置、OCR 检测模型、v5-server 识别模型和字典，共 11 个文件。`--all` 加入 mobile 识别模型，共 12 个文件。`extract` 只下载本次实际使用的模型文件。表格结构模型只在检出表格时启用。
- PDFium 依次查找 `PDF_STRUCTURE_PDFIUM_PATH` 指定的文件或目录、可执行文件同目录和其中的 `lib/`、系统库搜索路径、缓存目录。缺少 PDFium 时会按平台下载至 `~/.cache/pdf-structure/pdfium/`。
- Skill 引导程序把经过校验的 Release 缓存在 `~/.cache/pdf-structure/bin/v0.1.0/`。`PDF_STRUCTURE_BIN` 可指定用于 Skill 的可执行文件。

## 已知限制

- 手写签名、模糊扫描件、旋转的竖排文字及复杂表格可能需要人工核对。报告金额等关键数据时，可结合 JSON 坐标与原页核对。
- Markdown 表格按最大列数展开，合并单元格覆盖的位置留空。需要行列跨度时使用 JSON。
- 本地集成测试使用合成 PDF 和推理输出，无需下载 ONNX 模型。首次运行 PDF 集成测试时需要可用的 PDFium 动态库。

## 致谢 / Acknowledgments

感谢原项目提供原生文字层优先、表格识别及 OCR 的架构思路。此仓库为独立的 Rust 实现。 [zhengxin1993/pdf-structure](https://github.com/zhengxin1993/pdf-structure)

感谢模型作者和 ONNX 导出发布者。 [Microsoft Table Transformer](https://huggingface.co/microsoft/table-transformer-detection) · [GMFT TATR ONNX](https://huggingface.co/welcomyou/gmft-tatr-onnx) · [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) · [CnOCR](https://github.com/breezedeus/CnOCR) · [PDFium binaries](https://github.com/bblanchon/pdfium-binaries)

本项目使用 [MIT 许可证](LICENSE)。
