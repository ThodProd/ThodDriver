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

  # blue rounded body
  $bodyPath = New-RoundedPath (2 * $u) (2 * $u) (252 * $u) (252 * $u) (56 * $u)
  $bodyBrush = New-Object System.Drawing.Drawing2D.LinearGradientBrush ([System.Drawing.PointF]::new(0, 0)), ([System.Drawing.PointF]::new(0, $size)), ([System.Drawing.Color]::FromArgb(255, 66, 133, 247)), ([System.Drawing.Color]::FromArgb(255, 40, 90, 204))
  $g.FillPath($bodyBrush, $bodyPath)
  $bodyPath.Dispose(); $bodyBrush.Dispose()

  # chip pins
  $pinPen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 219, 232, 255)), ([Math]::Max(1.0, 13 * $u))
  $pinPen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
  $pinPen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
  foreach ($offset in @(-30, 0, 30)) {
    $x = 128 + $offset
    $g.DrawLine($pinPen, ($x * $u), (52 * $u), ($x * $u), (74 * $u))
    $g.DrawLine($pinPen, ($x * $u), (182 * $u), ($x * $u), (204 * $u))
    $y = 128 + $offset
    $g.DrawLine($pinPen, (52 * $u), ($y * $u), (74 * $u), ($y * $u))
    $g.DrawLine($pinPen, (182 * $u), ($y * $u), (204 * $u), ($y * $u))
  }
  $pinPen.Dispose()

  # chip body
  $chipPath = New-RoundedPath (74 * $u) (74 * $u) (108 * $u) (108 * $u) (18 * $u)
  $chipBrush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 244, 248, 255))
  $g.FillPath($chipBrush, $chipPath)
  $chipPath.Dispose(); $chipBrush.Dispose()

  # chip core
  $corePath = New-RoundedPath (104 * $u) (104 * $u) (48 * $u) (48 * $u) (9 * $u)
  $coreBrush = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 46, 99, 214))
  $g.FillPath($coreBrush, $corePath)
  $corePath.Dispose(); $coreBrush.Dispose()

  # core traces
  $tracePen = New-Object System.Drawing.Pen ([System.Drawing.Color]::FromArgb(255, 244, 248, 255)), ([Math]::Max(1.0, 5 * $u))
  $tracePen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
  $tracePen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
  $g.DrawLine($tracePen, (114 * $u), (118 * $u), (142 * $u), (118 * $u))
  $g.DrawLine($tracePen, (114 * $u), (128 * $u), (134 * $u), (128 * $u))
  $g.DrawLine($tracePen, (114 * $u), (138 * $u), (142 * $u), (138 * $u))
  $tracePen.Dispose()

  # update badge
  $badgeRing = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 40, 90, 204))
  $g.FillEllipse($badgeRing, (154 * $u), (154 * $u), (88 * $u), (88 * $u))
  $badgeRing.Dispose()
  $badge = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 53, 196, 106))
  $g.FillEllipse($badge, (162 * $u), (162 * $u), (72 * $u), (72 * $u))
  $badge.Dispose()
  $arrowPen = New-Object System.Drawing.Pen ([System.Drawing.Color]::White), ([Math]::Max(1.0, 10 * $u))
  $arrowPen.StartCap = [System.Drawing.Drawing2D.LineCap]::Round
  $arrowPen.EndCap = [System.Drawing.Drawing2D.LineCap]::Round
  $g.DrawLine($arrowPen, (198 * $u), (178 * $u), (198 * $u), (214 * $u))
  $g.DrawLine($arrowPen, (183 * $u), (200 * $u), (198 * $u), (215 * $u))
  $g.DrawLine($arrowPen, (213 * $u), (200 * $u), (198 * $u), (215 * $u))
  $arrowPen.Dispose()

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
