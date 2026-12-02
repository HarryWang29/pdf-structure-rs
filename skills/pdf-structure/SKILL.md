---
name: pdf-structure
description: 提取含表格的 PDF 或扫描件，将发票、报表和合同中的文字与单元格用于精确对账。适用于 pdftotext 打乱表格列或需要减少整页图像输入开销的任务。
---

# PDF 结构化提取

使用本 Skill 目录中的 `scripts/run.sh`，Windows 使用 `scripts/run.ps1`。两者透传下列命令，首次调用会校验 GitHub Release 的 SHA-256，并缓存可执行文件及运行库到 `~/.cache/pdf-structure/bin/`。

1. 运行 `info <pdf> --json`，查看总页数和各页的 `has_text_layer`。
2. 多页文档按相关页码运行 `extract <pdf> --pages 1-5,8 -f md -o /tmp/<name>.md`，Windows 用 `%TEMP%` 下的路径。扫描件正文提取与对账使用默认高精度识别；仅在快速翻找目录或定位页码时加 `--fast`（中文易漏字）。无框线表格漏检时尝试 `--table-threshold 0.3`。从标准输出的 JSON 摘要确认目标文件路径。
3. 按需读取目标文件。要保留合并单元格和页坐标时，改用 `-f json`，读取 `pages[].blocks[].cells`、`row_span` 和 `col_span`。

手写签名的识别有限。Markdown 表格按最大列数展开，合并区域内被覆盖的位置留空。
