# Optional local model for Select › Subject

Experimental, fork only. With the files below installed, the desktop app and `photocraft-cli` run
Select › Subject with BiRefNet lite on your computer. Nothing is uploaded and nothing is bundled
with PhotoCraft. Without the files, Select Subject uses the built-in method. The web build always
uses the built-in method.

## Install (Windows)

Needs Python 3.10–3.13 and about 2 GB of free disk space while converting.

```powershell
.\scripts\setup-subject-model.ps1            # or: -Python C:\path\to\python.exe
```

It downloads the author's weights and code at a pinned revision, converts them to ONNX with
[`export_subject_model.py`](../scripts/export_subject_model.py), downloads ONNX Runtime, and puts
these files in the models folder:

| File | What it is |
|---|---|
| `birefnet-lite.onnx` | the converted model, about 172 MB |
| `onnxruntime.dll` | runs the model |
| `onnxruntime_providers_shared.dll` | part of ONNX Runtime |
| `LICENSE-*.txt` | the licences of the above |

The folder is `%LOCALAPPDATA%\Photocraft\models` on Windows, `~/.local/share/photocraft/models` on
Linux and `~/Library/Application Support/Photocraft/models` on macOS. `PHOTOCRAFT_MODELS_DIR`
overrides it. Only put files there that you trust: the app loads the library in that folder.

On Linux and macOS, run the Python script and add `libonnxruntime.so` or `libonnxruntime.dylib`
by hand (1.32.0 is the version tested on Windows; 1.24.2 can't run this model). Those platforms
are untested.

To go back to the built-in method, delete the folder.

## Licences and training data

BiRefNet's code and weights are MIT, as is the Swin Transformer backbone the lite model builds on;
ONNX Runtime is MIT. The lite model card says it was trained on DIS-TR, part of the DIS5K dataset,
whose own terms allow only non-commercial research and education. Whether that limits use of the
trained weights is legally unsettled; get advice before shipping them or using them commercially.
The setup script does not download the Swin licence, so add it if you redistribute the model.

## Command

`select.subject` takes `"method"`:

- `"auto"` (default): the model when installed, else the built-in method.
- `"model"`: the model; an error when it isn't installed.
- `"builtin"`: the built-in method.

The result's `"method"` field says which one ran. If an installed model fails to run, the command
reports the error and leaves the selection alone.

## Limits

- One run took about 5 seconds, including opening and saving a 24-megapixel photo from the command
  line, and memory peaked at about 2.2 GB on an i7-11700F, on the CPU.
- The app shows a progress bar and Cancel while the model runs. The model reports no progress of
  its own, so the bar is estimated from the time taken. Cancelling discards the result, but the
  model finishes in the background first.
- It selects all the subjects it finds; it can't yet be told which one you want.
- Remove Background and Select and Mask still use the built-in method.
