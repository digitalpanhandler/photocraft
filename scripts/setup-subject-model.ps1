# Installs the optional local model for Select > Subject (docs/subject-model.md). Windows x64.
param(
    [string]$Python = "python",
    [string]$Dest = $(if ($env:PHOTOCRAFT_MODELS_DIR) { $env:PHOTOCRAFT_MODELS_DIR } else { "$env:LOCALAPPDATA\Photocraft\models" })
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$ortVersion = '1.32.0'

function Invoke-Checked([string]$Exe) {
    & $Exe @args
    if ($LASTEXITCODE -ne 0) { throw "$Exe failed with exit code $LASTEXITCODE" }
}

$work = Join-Path $env:TEMP 'photocraft-subject-model'
New-Item -ItemType Directory -Force $work, $Dest | Out-Null
$env:HF_HOME = Join-Path $work 'huggingface'

Invoke-Checked $Python -m venv "$work\venv"
$py = "$work\venv\Scripts\python.exe"
Invoke-Checked $py -m pip install --quiet torch torchvision --index-url https://download.pytorch.org/whl/cpu
Invoke-Checked $py -m pip install --quiet "transformers<5" timm einops kornia onnx

Invoke-Checked $py "$PSScriptRoot\export_subject_model.py" "$work\birefnet-lite.onnx"
Move-Item -Force "$work\birefnet-lite.onnx" "$Dest\birefnet-lite.onnx"

$name = "onnxruntime-win-x64-$ortVersion"
Invoke-WebRequest "https://github.com/microsoft/onnxruntime/releases/download/v$ortVersion/$name.zip" -OutFile "$work\$name.zip"
Expand-Archive -Force "$work\$name.zip" $work
Copy-Item -Force "$work\$name\lib\onnxruntime.dll", "$work\$name\lib\onnxruntime_providers_shared.dll" $Dest
Copy-Item -Force "$work\$name\LICENSE" "$Dest\LICENSE-onnxruntime.txt"
Copy-Item -Force "$work\$name\ThirdPartyNotices.txt" "$Dest\LICENSE-onnxruntime-third-party.txt"
Invoke-WebRequest 'https://raw.githubusercontent.com/ZhengPeng7/BiRefNet/main/LICENSE' -OutFile "$Dest\LICENSE-BiRefNet.txt"

Write-Host "Installed to $Dest. The working files in $work can be deleted."
