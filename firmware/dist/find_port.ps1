$ErrorActionPreference = 'SilentlyContinue'

# Find the COM port of the ESP32-C3 native USB Serial/JTAG (VID_303A / PID_1001).
# Output: exactly one line "COMx", or nothing when the board is not plugged in.

$devices = @(Get-CimInstance -ClassName Win32_PnPEntity | Where-Object {
    ($_.PNPDeviceID -like '*VID_303A*') -and
    ($_.PNPDeviceID -like '*PID_1001*') -and
    ($_.Name -match '\(COM\d+\)')
})

foreach ($d in $devices) {
    if ($d.Name -match '\(COM(\d+)\)') {
        Write-Output ('COM' + $Matches[1])
        break
    }
}
