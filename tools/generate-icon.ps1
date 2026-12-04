param([Parameter(Mandatory=$true)][string]$OutputPath)

Add-Type -AssemblyName System.Drawing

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

function New-IconBitmap([int]$size) {
  $u = $size / 256.0
  $bmp = New-Object System.Drawing.Bitmap $size, $size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.Clear([System.Drawing.Color]::Transparent)

  # dark rounded body
  $bodyPath = New-RoundedPath (2 * $u) (2 * $u) (252 * $u) (252 * $u) (56 * $u)
  $bodyBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush ([System.Drawing.PointF]::new(0, 0)), ([System.Drawing.PointF]::new(0, $size)), ([System.Drawing.Color]::FromArgb(255, 43, 43, 48)), ([System.Drawing.Color]::FromArgb(255, 20, 20, 23))
  $g.FillPath($bodyBrush, $bodyPath)
  $bodyPath.Dispose(); $bodyBrush.Dispose()

  if ($size -ge 32) {
    $borderPath = New-RoundedPath (3 * $u) (3 * $u) (250 * $u) (250 * $u) (55 * $u)
    $border = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(120, 86, 86, 96)), ([Math]::Max(1.0, 2 * $u))
    $g.DrawPath($border, $borderPath)
    $border.Dispose(); $borderPath.Dispose()
  }

  # thicker strokes for tiny frames so the mark stays readable
  $thick = if ($size -le 24) { 30.0 } else { 16.0 }

  # soft red glow around the scan ring
  if ($size -ge 32) {
    for ($i = 0; $i -lt 8; $i++) {
      $alpha = [int](20 - $i * 2.2)
      if ($alpha -le 0) { continue }
      $pad = 40 - $i * 3.5
      $pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb($alpha, 238, 50, 46)), ([Math]::Max(1.0, (2.5 + $i * 1.3) * $u))
      $pen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
      $pen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
      $g.DrawArc($pen, ($pad * $u), ($pad * $u), ((256 - 2 * $pad) * $u), ((256 - 2 * $pad) * $u), -90, 300)
      $pen.Dispose()
    }
  }

  # scan ring with a gap (like the progress ring on the home screen)
  $ring = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 238, 50, 46)), ([Math]::Max(1.0, $thick * $u))
  $ring.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
  $ring.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
  $g.DrawArc($ring, (40 * $u), (40 * $u), (176 * $u), (176 * $u), -90, 300)
  $ring.Dispose()

  # dark inner disc
  $innerR = 88.0 - $thick / 2.0 - 2.0
  $inner = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 25, 25, 28))
  $g.FillEllipse($inner, ((128 - $innerR) * $u), ((128 - $innerR) * $u), ((2 * $innerR) * $u), ((2 * $innerR) * $u))
  $inner.Dispose()

  # white T mark
  $barH = if ($size -le 24) { 36.0 } else { 26.0 }
  $barW = if ($size -le 24) { 100.0 } else { 84.0 }
  $top = 88.0
  $white = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 243, 246, 251))
  $barPath = New-RoundedPath ((128 - $barW / 2.0) * $u) ($top * $u) ($barW * $u) ($barH * $u) (($barH / 2.0) * $u)
  $g.FillPath($white, $barPath)
  $barPath.Dispose()
  $stemPath = New-RoundedPath ((128 - $barH / 2.0) * $u) ($top * $u) ($barH * $u) (80 * $u) (($barH / 2.0) * $u)
  $g.FillPath($white, $stemPath)
  $stemPath.Dispose(); $white.Dispose()

  $g.Dispose()
  return $bmp
}

# main icon: multi-size ICO with PNG-compressed frames
$sizes = 16, 24, 32, 48, 64, 128, 256
$parts = [System.Collections.Generic.List[byte[]]]::new()
foreach ($size in $sizes) {
  $bitmap = New-IconBitmap $size
  $stream = [IO.MemoryStream]::new()
  $bitmap.Save($stream, [System.Drawing.Imaging.ImageFormat]::Png)
  $parts.Add($stream.ToArray())
  $stream.Dispose(); $bitmap.Dispose()
}
$output = [IO.File]::Open($OutputPath, [IO.FileMode]::Create, [IO.FileAccess]::Write)
$writer = [IO.BinaryWriter]::new($output)
$writer.Write([UInt16]0); $writer.Write([UInt16]1); $writer.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
  $size = $sizes[$i]
  $writer.Write([byte]($size % 256)); $writer.Write([byte]($size % 256)); $writer.Write([byte]0); $writer.Write([byte]0)
  $writer.Write([UInt16]1); $writer.Write([UInt16]32); $writer.Write([UInt32]$parts[$i].Length); $writer.Write([UInt32]$offset)
  $offset += $parts[$i].Length
}
foreach ($part in $parts) { $writer.Write($part) }
$writer.Dispose(); $output.Dispose()

# 256 px PNG used inside the app header
$pngPath = Join-Path (Split-Path $OutputPath -Parent) 'app-icon.png'
$pixels = New-IconBitmap 256
$pixels.Save($pngPath, [System.Drawing.Imaging.ImageFormat]::Png)
$pixels.Dispose()
Write-Output "ICO: $OutputPath"
Write-Output "PNG: $pngPath"
