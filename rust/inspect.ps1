param([string]$Image)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
if (-not $Image) {
    Add-Type -AssemblyName System.Windows.Forms
    $dialog = New-Object System.Windows.Forms.OpenFileDialog
    $dialog.Filter = 'Camera images|*.jpg;*.jpeg;*.png'
    if ($dialog.ShowDialog() -ne 'OK') { exit 0 }
    $Image = $dialog.FileName
}
$source = Get-Item -LiteralPath $Image
$channel = if ($source.BaseName -match '_(\d+)_') { $Matches[1] } else { '8' }
$dir = New-Item -ItemType Directory -Force results
$output = Join-Path $dir ($source.BaseName + '-parking.jpg')
$env:ORT_DYLIB_PATH = Join-Path $PWD '.private/windows-runtime/onnxruntime.dll'
& 'rust/target/release/parking.exe' inspect $channel $source.FullName $output
if ($LASTEXITCODE) { exit $LASTEXITCODE }
Invoke-Item -LiteralPath $output
