@echo off
REM ---------------------------------------------------------------------------
REM Manual ESP-IDF environment for this machine.
REM
REM Why this exists:
REM   C:\esp\v6.1\esp-idf\export.bat cannot be used, because the esp-clangd
REM   version directory is in an inaccessible state (Access Denied). That makes
REM   `idf_tools.py export` (invoked by export.bat) fail. esp-clangd is only an
REM   IDE language server and is NOT needed to build or flash firmware, so the
REM   environment is set up by hand here instead.
REM
REM Usage:
REM   firmware\idf-env-manual.bat build
REM   firmware\idf-env-manual.bat menuconfig
REM   firmware\idf-env-manual.bat -p COM3 monitor
REM
REM NOTE on flashing:
REM   This board is an ESP32-C3 with native USB Serial/JTAG (VID_303A PID_1001).
REM   On Windows usbser.sys the esptool flasher stub cannot be uploaded, so
REM   `idf.py flash` fails with "Failed to start stub flasher". Flash with
REM   esptool directly using --no-stub, e.g. from firmware\blink\build:
REM
REM     esptool --chip esp32c3 -p COM3 -b 460800 --no-stub ^
REM       --before default-reset --after hard-reset write-flash ^
REM       --flash-mode dio --flash-freq 80m --flash-size 2MB ^
REM       0x0 bootloader\bootloader.bin ^
REM       0x8000 partition_table\partition-table.bin ^
REM       0x10000 blink.bin
REM
REM   (run that with the venv python:
REM    C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env\Scripts\python.exe -m esptool ...)
REM ---------------------------------------------------------------------------

REM MSYSTEM is inherited when launched from git-bash and breaks ESP-IDF scripts.
set MSYSTEM=

set "IDF_PATH=C:\esp\v6.1\esp-idf"
set "ESP_IDF_VERSION=6.1.0"
set "IDF_TOOLS_PATH=C:\Users\rachuawei\.espressif"
set "IDF_PYTHON_ENV_PATH=C:\Users\rachuawei\.espressif\python_env\idf6.1_py3.11_env"
set "ESP_ROM_ELFS_DIR=C:\Users\rachuawei\.espressif\tools\esp-rom-elfs\20241011"
set "OPENOCD_SCRIPTS=C:\Users\rachuawei\.espressif\tools\openocd-esp32\v0.12.0-esp32-20260703\openocd-esp32\share\openocd\scripts"

set "T=C:\Users\rachuawei\.espressif\tools"
set "PATH=%T%\cmake\4.0.3\bin;%T%\ninja\1.12.1;%T%\riscv32-esp-elf\esp-15.2.0_20251204\riscv32-esp-elf\bin;%T%\ccache\4.12.1\ccache-4.12.1-windows-x86_64;%T%\dfu-util\0.11\dfu-util-0.11-win64;%T%\openocd-esp32\v0.12.0-esp32-20260703\openocd-esp32\bin;%T%\idf-exe\1.0.3;%IDF_PYTHON_ENV_PATH%\Scripts;C:\Espressif\tools\python;%PATH%"

set "PY=%IDF_PYTHON_ENV_PATH%\Scripts\python.exe"

cd /d "%~dp0\blink"

%PY% "%IDF_PATH%\tools\idf.py" %*
