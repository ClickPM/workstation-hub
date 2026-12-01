param([string]$Tag = "run", [switch]$NoAbsMouse)
# E4 failover runner: start a stream, wait for the USB4 link to drop, then
# kill moonlight and relaunch against the Wi-Fi-reachable address.
$ErrorActionPreference = "Stop"
$ml = "$env:LOCALAPPDATA\Programs\Moonlight\6.2.0"
$out = "D:\target\e2-scratch\e4-$Tag.txt"
function ts { [DateTime]::Now.ToString("HH:mm:ss.fff") }
function log($m) { $l = "$(ts) $m"; Add-Content -Path $out -Value $l; Write-Output $l }
$common = @("Desktop", "--resolution", "3840x2160", "--fps", "60") + $(if ($NoAbsMouse) { @() } else { @("--absolute-mouse") }) + @("--capture-system-keys", "always", "--display-mode", "windowed")

log "== $Tag start"
$p1 = Start-Process -FilePath "$ml\Moonlight.exe" -WorkingDirectory $ml -ArgumentList (@("stream", "10.0.0.2") + $common) -RedirectStandardOutput "D:\target\e2-scratch\e4-$Tag-ml1.log" -RedirectStandardError "D:\target\e2-scratch\e4-$Tag-ml1.err" -PassThru
log "moonlight#1 pid=$($p1.Id) -> 10.0.0.2"
Start-Sleep -Seconds 12
$udp = Get-NetUDPEndpoint -OwningProcess $p1.Id -ErrorAction SilentlyContinue | Select-Object -ExpandProperty LocalAddress -Unique
log "moonlight#1 udp local addrs: $($udp -join ',')"
log "route 192.168.100.169 via: $((Find-NetRoute -RemoteIPAddress 192.168.100.169 | Select-Object -First 1).InterfaceAlias)"
log "READY - unplug the Thunderbolt cable now"

while ($true) {
    $a = Get-NetAdapter | Where-Object InterfaceDescription -like "USB4*"
    if (-not $a -or $a.Status -ne "Up") { break }
    Start-Sleep -Milliseconds 100
}
log "USB4 link down detected (status=$($a.Status))"
Stop-Process -Id $p1.Id -Force -ErrorAction SilentlyContinue
log "moonlight#1 killed"
$p2 = Start-Process -FilePath "$ml\Moonlight.exe" -WorkingDirectory $ml -ArgumentList (@("stream", "192.168.100.169") + $common) -RedirectStandardOutput "D:\target\e2-scratch\e4-$Tag-ml2.log" -RedirectStandardError "D:\target\e2-scratch\e4-$Tag-ml2.err" -PassThru
log "moonlight#2 pid=$($p2.Id) -> 192.168.100.169"
$t0 = [DateTime]::Now
while (([DateTime]::Now - $t0).TotalSeconds -lt 25) {
    $r = Find-NetRoute -RemoteIPAddress 192.168.100.169 -ErrorAction SilentlyContinue | Select-Object -First 1
    $hit = Select-String -Path "D:\target\e2-scratch\e4-$Tag-ml2.err" -Pattern "Received first video packet" -ErrorAction SilentlyContinue | Select-Object -Last 1
    if ($hit -and ($hit.Line -match "first video packet")) { log "first video packet seen: $($hit.Line)"; break }
    Start-Sleep -Milliseconds 200
}
log "route 192.168.100.169 via: $($r.InterfaceAlias)"
$udp2 = Get-NetUDPEndpoint -OwningProcess $p2.Id -ErrorAction SilentlyContinue | Select-Object -ExpandProperty LocalAddress -Unique
log "moonlight#2 udp local addrs: $($udp2 -join ',')"
log "== $Tag end (moonlight#2 left running)"
