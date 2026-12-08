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
    try {
        $task.Wait(-1) | Out-Null
    }
    catch {
        $ex = $_.Exception
        while ($null -ne $ex.InnerException) { $ex = $ex.InnerException }
        throw ('await-failed: ' + $ex.GetType().FullName + ': ' + $ex.Message)
    }
    $task.Result
}

[Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Storage.StorageFile, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
[Windows.Storage.Streams.DataWriter, Windows.Foundation, ContentType = WindowsRuntime] | Out-Null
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
    # WinRT StorageFile 只认反斜杠；从 POSIX shell / Rust Path::display 传过来的
    # 路径可能是 E:/... 形式，统一归一化，否则报「路径包含一个或多个无效字符」。
    if ($path -match '^[A-Za-z]:/') { $path = $path.Replace('/', '\') }
    $engine = Get-Engine
    if (-not $engine) { throw 'no-ocr-engine' }
    $file = $null
    $stream = $null
    $decoder = $null
    $bitmap = $null
    try {
        # 先把图片整体读进内存再解码。WinRT 直接用文件流解码会建立内存映射，句柄
        # 释放不及时，宿主随后覆盖同名文件就会拿到 ERROR_USER_MAPPED_FILE(1224)。
        $bytes = [System.IO.File]::ReadAllBytes($path)
        try {
            $stream = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
            $writer = New-Object Windows.Storage.Streams.DataWriter -ArgumentList $stream
            $writer.WriteBytes($bytes)
            [void](Await ($writer.StoreAsync()) ([uint32]))
            [void]$writer.DetachStream()
            [void]$stream.Seek(0)
            $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        }
        catch {
            # 老系统没有 InMemoryRandomAccessStream 时退回文件流（会锁文件，但不至于不能用）
            if ($null -ne $stream) { try { $stream.Dispose() } catch { $null = $_ } }
            $stream = $null
            $file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($path)) ([Windows.Storage.StorageFile])
            $stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
            $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        }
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
    finally {
        # 显式关闭：靠 GC 回收太慢，句柄攒着既占内存也可能锁住文件
        if ($null -ne $bitmap) { try { $bitmap.Dispose() } catch { $null = $_ }; $bitmap = $null }
        if ($null -ne $stream) { try { $stream.Dispose() } catch { $null = $_ }; $stream = $null }
        $writer = $null
        $decoder = $null
        $file = $null
    }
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
            $msg = ($_.Exception.Message -replace '[\r\n"]', ' ')
            $json = '{"ok":false,"error":"' + $msg + '"}'
        }
        [Console]::Out.WriteLine($json)
        [Console]::Out.Flush()
    }
    exit 0
}

$json = Recognize-Lines $ImagePath
[System.IO.File]::WriteAllText($OutPath, $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Output $json
