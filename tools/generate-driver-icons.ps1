$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

# Source: Segoe Fluent Icons (Windows 11 system icon font).
$fontPath = 'C:\Windows\Fonts\SegoeIcons.ttf'
if (-not (Test-Path $fontPath)) { throw "Segoe Fluent Icons not found: $fontPath" }

$project = Split-Path $PSScriptRoot -Parent
$outDir = Join-Path $project 'assets\icons'
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$fontCollection = New-Object System.Drawing.Text.PrivateFontCollection
$fontCollection.AddFontFile($fontPath)
$glyphFont = New-Object System.Drawing.Font($fontCollection.Families[0], 96, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
$format = New-Object System.Drawing.StringFormat
$format.Alignment = [System.Drawing.StringAlignment]::Center
$format.LineAlignment = [System.Drawing.StringAlignment]::Center
$white = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::White)

function New-RoundedPath([float]$x, [float]$y, [float]$w, [float]$h, [float]$r) {
  $path = New-Object System.Drawing.Drawing2D.GraphicsPath
  $d = $r * 2
  $path.AddArc($x, $y, $d, $d, 180, 90)
  $path.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
  $path.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90)
  $path.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
  $path.CloseFigure()
  return $path
}

# Render the glyph on a transparent canvas and measure the ink bounds.
# Icon fonts have different side bearings, so the ink can look shifted left.
function Get-GlyphInk([int]$code) {
  $canvasSize = 128
  $canvas = New-Object System.Drawing.Bitmap $canvasSize, $canvasSize, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $gfx = [System.Drawing.Graphics]::FromImage($canvas)
  $gfx.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $gfx.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit
  $gfx.Clear([System.Drawing.Color]::Transparent)
  $gfx.DrawString([char]$code, $glyphFont, $white, (New-Object System.Drawing.RectangleF 0, 0, $canvasSize, $canvasSize), $format)
  $gfx.Dispose()

  $rect = New-Object System.Drawing.Rectangle 0, 0, $canvasSize, $canvasSize
  $data = $canvas.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $stride = $data.Stride
  $bytes = New-Object byte[] ($stride * $canvasSize)
  [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
  $canvas.UnlockBits($data)

  $minX = $canvasSize; $minY = $canvasSize; $maxX = -1; $maxY = -1
  for ($y = 0; $y -lt $canvasSize; $y++) {
    $row = $y * $stride
    for ($x = 0; $x -lt $canvasSize; $x++) {
      if ($bytes[$row + $x * 4 + 3] -gt 8) {
        if ($x -lt $minX) { $minX = $x }
        if ($x -gt $maxX) { $maxX = $x }
        if ($y -lt $minY) { $minY = $y }
        if ($y -gt $maxY) { $maxY = $y }
      }
    }
  }
  if ($maxX -lt $minX -or $maxY -lt $minY) { throw ('Empty glyph: {0:X4}' -f $code) }

  $inkW = $maxX - $minX + 1
  $inkH = $maxY - $minY + 1
  $ink = New-Object System.Drawing.Bitmap $inkW, $inkH, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $inkGfx = [System.Drawing.Graphics]::FromImage($ink)
  $inkGfx.DrawImage($canvas, (New-Object System.Drawing.Rectangle 0, 0, $inkW, $inkH), (New-Object System.Drawing.Rectangle $minX, $minY, $inkW, $inkH), [System.Drawing.GraphicsUnit]::Pixel)
  $inkGfx.Dispose()
  $canvas.Dispose()
  return @($ink, $inkW, $inkH)
}

# name, glyph code point, background RGB
$icons = @(
  @('bluetooth', 0xE702, 0x1F7AEA),
  @('network',   0xE952, 0x2585D8),
  @('system',    0xE968, 0x5B6B82),
  @('display',   0xE7F4, 0x8A5CF6),
  @('audio',     0xE969, 0xE06A2B),
  @('usb',       0xE88E, 0x16A6A0),
  @('input',     0xE961, 0x4F86E8),
  @('printer',   0xE749, 0x77828F),
  @('storage',   0xE963, 0x2FA36B)
)

foreach ($item in $icons) {
  $name = $item[0]
  $code = [int]$item[1]
  $rgb = [int]$item[2]
  $r = [int](($rgb -shr 16) -band 255)
  $g = [int](($rgb -shr 8) -band 255)
  $b = [int]($rgb -band 255)

  $inkInfo = Get-GlyphInk $code
  $ink = $inkInfo[0]
  $inkW = [int]$inkInfo[1]
  $inkH = [int]$inkInfo[2]
  $target = 36.0
  $scale = $target / [Math]::Max($inkW, $inkH)
  $destW = $inkW * $scale
  $destH = $inkH * $scale
  $destX = (64.0 - $destW) / 2.0
  $destY = (64.0 - $destH) / 2.0

  $bmp = New-Object System.Drawing.Bitmap 64, 64, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $gfx = [System.Drawing.Graphics]::FromImage($bmp)
  $gfx.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $gfx.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $gfx.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $gfx.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
  $gfx.Clear([System.Drawing.Color]::Transparent)

  $path = New-RoundedPath 2 2 60 60 14
  $brush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, $r, $g, $b))
  $gfx.FillPath($brush, $path)
  $highlight = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(26, 255, 255, 255))
  $gfx.FillPath($highlight, (New-RoundedPath 2 2 60 30 14))
  $gfx.DrawImage($ink, (New-Object System.Drawing.RectangleF $destX, $destY, $destW, $destH))

  $bmp.Save((Join-Path $outDir ($name + '.png')), [System.Drawing.Imaging.ImageFormat]::Png)
  $highlight.Dispose(); $brush.Dispose(); $path.Dispose(); $gfx.Dispose(); $bmp.Dispose(); $ink.Dispose()
  Write-Output (Join-Path $outDir ($name + '.png'))
}

$white.Dispose(); $format.Dispose(); $glyphFont.Dispose()
