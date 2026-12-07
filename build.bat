@echo off
setlocal
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
	for /f "usebackq delims=" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSPATH=%%i"
)
if defined VSPATH (
	call "%VSPATH%\VC\Auxiliary\Build\vcvars64.bat" >nul
) else (
	echo [!] MSVC not found; run this from a "x64 Native Tools" prompt or install Build Tools.
)
cargo build --release %*
