@echo off
setlocal EnableExtensions
cd /d "%~dp0"
title ZKEY ESP32-C3 Firmware Flasher

set "CHIP=esp32c3"
set "BAUD=460800"
set "FLASH_SIZE=4MB"
set "BOOT=bootloader.bin"
set "PART=partition-table.bin"
set "APP=hid_keyboard.bin"
set "CHECKONLY="
set "PORT="
set "PORTSRC="

set "A1=%~1"
set "A2=%~2"

if /i "%A1%"=="--help" goto usage
if /i "%A1%"=="-h" goto usage
if /i "%A1%"=="--check" set "CHECKONLY=1"
if /i "%A1%"=="--check" goto arg_check_port
if not "%A1%"=="" if "%A1:~0,1%"=="-" goto bad_arg
if not "%A1%"=="" set "PORT=%A1%"
goto args_done

:arg_check_port
if not "%A2%"=="" set "PORT=%A2%"

:args_done
echo.
echo ============================================================
echo  ZKEY ESP32-C3 BLE HID firmware - one-click flasher
echo  Chip   : esp32c3 / 4MB flash / USB Serial-JTAG VID_303A PID_1001
echo  Images : 0x0 bootloader ^| 0x8000 partition ^| 0x10000 app
echo ============================================================
echo.

for %%F in ("%BOOT%" "%PART%" "%APP%") do (
  if not exist "%%~F" (
    echo [ERROR] Missing firmware file: %%~F
    echo         Unzip the whole package before running flash.bat
    goto fail
  )
)
echo [INFO] Images  : %BOOT%, %PART%, %APP% - all present

set "PY=C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe"
if exist "%PY%" goto py_found
set "PY="
for /f "delims=" %%P in ('where python 2^>nul') do if not defined PY set "PY=%%P"
if defined PY goto py_found
echo [ERROR] Python 3 was not found on this machine.
echo         Install Python 3, or edit the PY= line in flash.bat
goto fail

:py_found
echo [INFO] Python  : %PY%

"%PY%" -m esptool version >nul 2>&1
if errorlevel 1 goto no_esptool
for /f "delims=" %%V in ('"%PY%" -m esptool version 2^>nul') do (
  echo [INFO] esptool : %%V
  goto esptool_ver_done
)
:esptool_ver_done
goto esptool_ok

:no_esptool
echo [ERROR] esptool is not installed for this Python.
echo         Run:  "%PY%" -m pip install esptool
goto fail

:esptool_ok
if defined PORT goto port_set
for /f "delims=" %%P in ('powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0find_port.ps1"') do set "PORT=%%P"
if defined PORT goto port_auto
set "PORT=COM3"
set "PORTSRC=fallback, no VID_303A/PID_1001 device detected"
goto port_set

:port_auto
set "PORTSRC=auto-detected VID_303A/PID_1001"
goto port_set

:port_set
if not defined PORTSRC set "PORTSRC=manual override"
echo [INFO] Port    : %PORT%  [%PORTSRC%]
echo.
echo [CMD] "%PY%" -m esptool --chip %CHIP% -p %PORT% -b %BAUD% --no-stub --before default-reset --after hard-reset write-flash --flash-mode dio --flash-freq 80m --flash-size %FLASH_SIZE% 0x0 "%BOOT%" 0x8000 "%PART%" 0x10000 "%APP%"

if defined CHECKONLY goto check_only

echo.
echo [NOTE] Close idf.py monitor, zkey.exe and any serial tool first.
echo [NOTE] After flashing: on the phone FORGET/UNPAIR 'ZKey',
echo        then pair again. Re-connecting alone is NOT enough.
echo.

"%PY%" -m esptool --chip %CHIP% -p %PORT% -b %BAUD% --no-stub --before default-reset --after hard-reset write-flash --flash-mode dio --flash-freq 80m --flash-size %FLASH_SIZE% 0x0 "%BOOT%" 0x8000 "%PART%" 0x10000 "%APP%"
if errorlevel 1 goto flash_failed

echo.
echo [OK] Flash finished. Expect 3x "Hash of data verified" and "Hard resetting".
echo [NEXT] Phone: forget ZKey then pair again; then run zkey.exe.
echo.
pause
exit /b 0

:check_only
echo.
echo [CHECK] Self-check only: no hardware was accessed, nothing written or reset.
echo [CHECK] Files, Python, esptool and port are ready.
echo [CHECK] Run flash.bat without --check to actually flash.
echo.
exit /b 0

:flash_failed
echo.
echo [FAILED] esptool returned an error. Common causes:
echo          - COM port occupied by monitor / zkey.exe / serial tool
echo          - board not plugged in, or wrong COM number (try: flash.bat COM5)
echo          - board not in download mode (hold BOOT, tap RESET, retry)
echo          - missing --no-stub (this script already adds it)
echo.
goto fail

:bad_arg
echo [ERROR] Unknown option: %A1%
goto usage

:usage
echo.
echo Usage:
echo   flash.bat                  auto-detect COM port and flash
echo   flash.bat COM5             use a specific COM port
echo   flash.bat --check          self-check only, no hardware access
echo   flash.bat --check COM5     self-check with a specific port
echo   flash.bat --help           show this help
echo.
exit /b 0

:fail
echo [FAILED] Nothing was changed. See messages above.
if defined CHECKONLY exit /b 1
echo.
pause
exit /b 1
