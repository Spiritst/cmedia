[CmdletBinding()]
param([switch]$Offline, [switch]$NativeOnly)
$ErrorActionPreference = 'Stop'
$sdk = if ($env:CANDLE_ROOT) { $env:CANDLE_ROOT } else { Split-Path (Split-Path $PSScriptRoot -Parent) -Parent }
$builder = Join-Path $sdk 'scripts/build-native-package.ps1'
$options = @{PackageRoot = $PSScriptRoot; Crate = 'candle_media'; Offline = $Offline; NativeOnly = $NativeOnly}
& $builder @options
& $builder @options -Suffix '-system' -NoDefaultFeatures
& $builder @options -Suffix '-portable' -Features 'portable'
