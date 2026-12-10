# Starts the app unpacked from the installer and fails when Windows cannot load it or one of its
# DLLs. Any other early exit is only a warning: the runner has no display, audio or game window.
param(
  [Parameter(Mandatory = $true)][string]$Executable,
  [int]$Seconds = 20
)
$ErrorActionPreference = "Stop"

# Child processes inherit the error mode: a missing DLL then fails fast instead of opening a
# dialog that would wait forever on a machine nobody is looking at.
Add-Type -Namespace Native -Name Kernel32 -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);'
[void][Native.Kernel32]::SetErrorMode(0x0001 -bor 0x0002)

$process = Start-Process -FilePath $Executable -WorkingDirectory (Split-Path $Executable) -PassThru
# Without an open handle PowerShell may report no exit code once the process is gone.
$null = $process.Handle
Start-Sleep -Seconds $Seconds

if (-not $process.HasExited) {
  Write-Host "the app is still running after $Seconds s"
  Stop-Process -Id $process.Id -Force
  exit 0
}

$code = [int]$process.ExitCode
$hex = "0x{0:X8}" -f $code
# NTSTATUS codes as signed 32-bit exit codes: STATUS_DLL_NOT_FOUND (0xC0000135),
# STATUS_ENTRYPOINT_NOT_FOUND (0xC0000139), STATUS_INVALID_IMAGE_FORMAT (0xC000007B),
# STATUS_DLL_INIT_FAILED (0xC0000142).
$loaderFailures = @(-1073741515, -1073741511, -1073741701, -1073741502)
if ($loaderFailures -contains $code) {
  Write-Host "::error::the app could not be loaded ($hex): a DLL is missing or does not match"
  exit 1
}
Write-Host "::warning::the app exited after less than $Seconds s with code $hex"
exit 0
