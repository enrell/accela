# Regenerate every icon from assets/icon.png (made with Google's Nano Banana 3).
#
#   pwsh scripts/make-icons.ps1
#
# The outputs are committed, so this only has to run after that picture changes. Windows only:
# it scales with System.Drawing.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot '..\assets' | Resolve-Path
$source = [Drawing.Bitmap]::new((Join-Path $assets 'icon.png'))

function New-Icon([int] $size) {
    # Premultiplied, or the invisible pixels around the tile would tint its edge.
    $icon = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppPArgb)
    $g = [Drawing.Graphics]::FromImage($icon)
    $g.CompositingMode = 'SourceCopy'
    $g.InterpolationMode = 'HighQualityBicubic'
    $g.PixelOffsetMode = 'HighQuality'
    $mirror = [Drawing.Imaging.ImageAttributes]::new()
    $mirror.SetWrapMode('TileFlipXY')
    $all = [Drawing.Rectangle]::new(0, 0, $size, $size)
    $g.DrawImage($source, $all, 0, 0, $source.Width, $source.Height, 'Pixel', $mirror)
    $g.Dispose()
    $icon
}

function Get-Png($icon) {
    $out = [IO.MemoryStream]::new()
    $icon.Save($out, [Drawing.Imaging.ImageFormat]::Png)
    , $out.ToArray()
}

# A 32-bit bitmap as icons hold it: twice as tall, for the mask, and upside down.
function Get-Dib($icon) {
    $n = $icon.Width
    $out = [IO.MemoryStream]::new()
    $w = [IO.BinaryWriter]::new($out)
    $maskRow = [int][Math]::Ceiling($n / 32) * 4
    foreach ($v in 40, $n, ($n * 2)) { $w.Write([int] $v) }
    $w.Write([int16] 1); $w.Write([int16] 32)
    foreach ($v in 0, ($n * $n * 4 + $maskRow * $n), 0, 0, 0, 0) { $w.Write([int] $v) }
    for ($y = $n - 1; $y -ge 0; $y--) { for ($x = 0; $x -lt $n; $x++) { $w.Write($icon.GetPixel($x, $y).ToArgb()) } }
    for ($y = $n - 1; $y -ge 0; $y--) {
        $row = [byte[]]::new($maskRow)
        for ($x = 0; $x -lt $n; $x++) {
            if ($icon.GetPixel($x, $y).A -lt 128) { $row[$x -shr 3] = $row[$x -shr 3] -bor (128 -shr ($x -band 7)) }
        }
        $w.Write($row)
    }
    , $out.ToArray()
}

foreach ($size in 16, 24, 32, 48, 64, 128, 256, 512) {
    $dir = Join-Path $assets "icons\hicolor\${size}x$size\apps"
    New-Item -ItemType Directory -Force $dir | Out-Null
    [IO.File]::WriteAllBytes((Join-Path $dir 'accela.png'), (Get-Png (New-Icon $size)))
}

# Windows picks an entry by DPI: 16/20/24/32 are the title bar and 24/32/40/48 the taskbar at
# 100-200 %. The 256 px entry is a PNG and the others are bitmaps, the layout every Windows
# version reads.
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$entries = foreach ($size in $sizes) { , $(if ($size -eq 256) { Get-Png (New-Icon $size) } else { Get-Dib (New-Icon $size) }) }
$out = [IO.MemoryStream]::new()
$w = [IO.BinaryWriter]::new($out)
foreach ($v in 0, 1, $sizes.Count) { $w.Write([int16] $v) }
$at = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $side = [byte] ($sizes[$i] -band 255)
    $w.Write($side); $w.Write($side); $w.Write([int16] 0)
    $w.Write([int16] 1); $w.Write([int16] 32)
    $w.Write([int] $entries[$i].Length); $w.Write([int] $at)
    $at += $entries[$i].Length
}
foreach ($e in $entries) { $w.Write([byte[]] $e) }
[IO.File]::WriteAllBytes((Join-Path $assets 'accela.ico'), $out.ToArray())
