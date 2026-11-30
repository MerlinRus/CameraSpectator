@echo off
pushd "%~dp0"
powershell -NoProfile -ExecutionPolicy RemoteSigned -File "rust\inspect.ps1" "%~1"
if errorlevel 1 pause
popd
