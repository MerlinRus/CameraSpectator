@echo off
pushd "%~dp0"
set "PATH=%CD%\.private\windows-runtime;%PATH%"
set "ORT_DYLIB_PATH=%CD%\.private\windows-runtime\onnxruntime.dll"
"rust\target\release\parking.exe" serve
if errorlevel 1 pause
popd
