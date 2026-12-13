# AutoMix 运行时与模型目录

本目录存放智能混音（AutoMix）音频分析进程 `automix-analyzer` 所需的运行时与模型文件：

- `onnxruntime.dll` / `onnxruntime_providers_shared.dll` / `DirectML.dll`
- `beat_this.onnx`
- `mel-filterbank.bin`
- `UVR-MDX-NET-Voc_FT.onnx`

可通过以下命令下载或从本地已有依赖目录校验复制：

```bash
pnpm automix:deps
# 或从本地已有依赖目录复制并校验 SHA-256：
node scripts/setup-automix-deps.mjs --from <本地依赖目录>
```
