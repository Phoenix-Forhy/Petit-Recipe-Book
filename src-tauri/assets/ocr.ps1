param(
    [string]$ImagePath,
    [string]$OutPath,
    [switch]$Serve
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime | Out-Null

$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    })[0]

function Await($op, $type) {
    $task = $asTaskGeneric.MakeGenericMethod($type).Invoke($null, @($op))
    $task.Wait(-1) | Out-Null
    $task.Result
}

[Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Storage.StorageFile, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Globalization.Language, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null

$script:engine = $null

function Get-Engine() {
    if ($script:engine) { return $script:engine }
    $langs = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
    $tags = @($langs | ForEach-Object { $_.LanguageTag })
    foreach ($tag in @('zh-Hans-CN', 'zh-Hans', 'zh-CN')) {
        if ($tags -contains $tag) {
            $e = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage([Windows.Globalization.Language]::new($tag))
            if ($e) { $script:engine = $e; return $e }
        }
    }
    $script:engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    return $script:engine
}

function Recognize-Lines($path) {
    $engine = Get-Engine
    if (-not $engine) { throw 'no-ocr-engine' }
    $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
    $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
    $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $result = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])

    $out = New-Object System.Collections.ArrayList
    foreach ($line in $result.Lines) {
        if ($line.Words.Count -eq 0) { continue }
        $minX = [double]::MaxValue; $minY = [double]::MaxValue
        $maxX = 0.0; $maxY = 0.0
        foreach ($w in $line.Words) {
            $r = $w.BoundingRect
            if ($r.X -lt $minX) { $minX = $r.X }
            if ($r.Y -lt $minY) { $minY = $r.Y }
            if (($r.X + $r.Width) -gt $maxX) { $maxX = $r.X + $r.Width }
            if (($r.Y + $r.Height) -gt $maxY) { $maxY = $r.Y + $r.Height }
        }
        [void]$out.Add([pscustomobject]@{
                text = $line.Text
                x    = [int][math]::Round($minX)
                y    = [int][math]::Round($minY)
                w    = [int][math]::Round($maxX - $minX)
                h    = [int][math]::Round($maxY - $minY)
            })
    }
    $payload = [pscustomobject]@{
        ok     = $true
        width  = $decoder.PixelWidth
        height = $decoder.PixelHeight
        lines  = $out
    }
    return ($payload | ConvertTo-Json -Depth 5 -Compress)
}

if ($Serve) {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    while ($true) {
        $line = [Console]::In.ReadLine()
        if ($null -eq $line) { break }
        $line = $line.Trim()
        if ($line.Length -eq 0) { continue }
        try {
            $json = Recognize-Lines $line
        }
        catch {
            $json = '{"ok":false,"error":"' + ($_.Exception.Message -replace '"', '') + '"}'
        }
        [Console]::Out.WriteLine($json)
        [Console]::Out.Flush()
    }
    exit 0
}

$json = Recognize-Lines $ImagePath
[System.IO.File]::WriteAllText($OutPath, $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Output $json
