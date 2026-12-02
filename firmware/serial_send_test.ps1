# serial_send_test.ps1
# Stage 1.7 serial-path test (PowerShell). Sends ASCII over COM3 to the ESP32-C3
# firmware's serial_test task (stdin = USB Serial/JTAG CDC = COM3).
#
# Prereqs:
#   - firmware flashed & running (phase1 sec 1.8)
#   - COM3 NOT occupied by idf.py monitor (COM3 is exclusive)
#
# Usage:
#   Interactive (recommended):
#     powershell -ExecutionPolicy Bypass -File serial_send_test.ps1
#     then just type characters; each keypress is sent to the device.
#   Auto-send:
#     powershell -ExecutionPolicy Bypass -File serial_send_test.ps1 -Send "hi"
#
# Notes:
#   - main console is USB Serial/JTAG (COM3); stdin AND stdout both go to COM3.
#   - char -> firmware serial_test -> ascii_to_keycode -> hid_send_key.
#   - if phone paired+encrypted: char goes to phone over BLE (this window shows
#     only firmware logs: recv / sending).
#   - if not paired yet: log shows "dropped key ...: not connected" (expected
#     gating) -> go pair the phone first.

param(
    [string]$Send = "",
    [string]$Port = "COM3",
    [int]$Baud = 115200,
    [int]$CharDelayMs = 300,
    [int]$ListenSeconds = 6
)

$sp = New-Object System.IO.Ports.SerialPort($Port, $Baud, "None", 8, "One")
try {
    $sp.Open()
} catch {
    Write-Host "Cannot open $Port : $_"
    Write-Host "Check: 1) board connected & firmware running; 2) idf.py monitor is closed (COM3 exclusive)."
    exit 1
}
Write-Host "Opened $Port @ ${Baud}. Press Ctrl+C to quit." -ForegroundColor Green
Start-Sleep -Milliseconds 300

function Drain-Log {
    if ($sp.BytesToRead -gt 0) {
        Write-Host -NoNewline $sp.ReadExisting()
    }
}

try {
    if ($Send -ne "") {
        Write-Host "Auto-send: [$Send]"
        foreach ($ch in $Send.ToCharArray()) {
            $sp.Write($ch)
            Start-Sleep -Milliseconds $CharDelayMs
            Drain-Log
        }
        Write-Host ""
        Write-Host "Listening for device echo ${ListenSeconds}s ..."
        $end = [DateTime]::Now.AddSeconds($ListenSeconds)
        while ([DateTime]::Now -lt $end) {
            Drain-Log
            Start-Sleep -Milliseconds 30
        }
        Write-Host "`nDone."
    } else {
        Write-Host "Interactive mode: type characters to send (device logs echo live)."
        while ($true) {
            $key = $Host.UI.RawUI.ReadKey("NoEcho,IncludeKeyDown")
            if ($key.Character -ne 0) {
                $sp.Write($key.Character)
                Start-Sleep -Milliseconds 60
                Drain-Log
            }
        }
    }
} finally {
    if ($sp.IsOpen) { $sp.Close() }
}
