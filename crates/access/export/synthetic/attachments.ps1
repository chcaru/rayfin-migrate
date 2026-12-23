#requires -Version 5.1
param([Parameter(Mandatory)][string]$Directory)
. (Join-Path $PSScriptRoot 'common.ps1')
$root = New-FixtureFolder $Directory
$source = New-FixtureFolder (Join-Path $root 'originals')
$database = Join-Path $root 'attachments.accdb'
$unicode = ([string][char]0x6587) + [char]::ConvertFromUtf32(0x1f9ea) + '.txt'
$text = Join-Path $source 'repeat.txt'
$bitmap = Join-Path $source 'blocks.bmp'
$zip = Join-Path $source 'packed.zip'
$empty = Join-Path $source 'empty.txt'
$binary = Join-Path $source 'all-bytes.bin'
$named = Join-Path $source $unicode
[IO.File]::WriteAllText($text, ('invented repeat ' * 128), $script:Utf8)
[IO.File]::WriteAllBytes($empty, [byte[]]@())
[IO.File]::WriteAllBytes($binary, [byte[]]((0..255) + (13, 10, 0, 26, 10)))
[IO.File]::WriteAllText($named, 'invented unicode name', $script:Utf8)
$stream = [IO.File]::Create($bitmap)
$writer = [IO.BinaryWriter]::new($stream)
try {
    $writer.Write([uint16]0x4d42)
    foreach ($word in 822, 0, 54, 40, 16, 16) { $writer.Write([int]$word) }
    $writer.Write([uint16]1)
    $writer.Write([uint16]24)
    foreach ($word in 0, 768, 0, 0, 0, 0) { $writer.Write([int]$word) }
    $writer.Write([byte[]]::new(768))
} finally { $writer.Dispose() }
Add-Type -AssemblyName System.IO.Compression
$stream = [IO.File]::Create($zip)
try {
    $archive = [IO.Compression.ZipArchive]::new($stream, 'Create', $true)
    try {
        $entry = $archive.CreateEntry('contents.txt')
        $entry.LastWriteTime = [DateTimeOffset]::new(2000,1,1,0,0,0,[TimeSpan]::Zero)
        $payload = $entry.Open()
        try {
            $bytes = $script:Utf8.GetBytes('invented zip contents')
            $payload.Write($bytes, 0, $bytes.Length)
        } finally { $payload.Dispose() }
    } finally { $archive.Dispose() }
} finally { $stream.Dispose() }

$expected = @(
    @{id=1; label='left'; field='Files'; source=$text},
    @{id=1; label='left'; field='Files'; source=$bitmap},
    @{id=1; label='left'; field='Files'; source=$zip},
    @{id=1; label='left'; field='Files'; source=$binary},
    @{id=1; label='right'; field='Files'; source=$text},
    @{id=1; label='right'; field='Files'; source=$named},
    @{id=1; label='right'; field='Other'; source=$empty}
)
Invoke-FixtureEngine $database $true {
    param($db)
    $table = $db.CreateTableDef('Documents')
    $table.Fields.Append($table.CreateField('Id', 4))
    $table.Fields.Append($table.CreateField('Label', 10, 12))
    $table.Fields.Append($table.CreateField('Files', 101))
    $table.Fields.Append($table.CreateField('Other', 101))
    $key = $table.CreateIndex('PrimaryKey')
    $key.Primary = $true
    foreach ($name in 'Id', 'Label') {
        $column = $key.CreateField($name)
        if ($name -eq 'Label') { $column.Attributes = 1 }
        $key.Fields.Append($column)
    }
    $table.Indexes.Append($key)
    $db.TableDefs.Append($table)
    foreach ($row in "1,'left'", "1,'right'", "2,'none'") {
        $db.Execute("INSERT INTO [Documents] ([Id], [Label]) VALUES ($row)", 128)
    }
    foreach ($file in $expected) {
        $record = $db.OpenRecordset("SELECT * FROM [Documents] WHERE [Id]=$($file.id) AND [Label]='$($file.label)'")
        try {
            $record.Edit()
            $child = $record.Fields.Item($file.field).Value
            try {
                $child.AddNew()
                $child.Fields.Item('FileData').LoadFromFile($file.source)
                $child.Update()
            } finally { $child.Close() }
            $record.Update()
        } finally { $record.Close() }
    }
}

$facts = @(Invoke-FixtureEngine $database $false {
    param($db)
    foreach ($file in $expected) {
        $record = $db.OpenRecordset("SELECT [$($file.field)] FROM [Documents] WHERE [Id]=$($file.id) AND [Label]='$($file.label)'", 4)
        try {
            $child = $record.Fields.Item(0).Value
            try {
                while (!$child.EOF -and $child.Fields.Item('FileName').Value -cne [IO.Path]::GetFileName($file.source)) {
                    $child.MoveNext()
                }
                if ($child.EOF) { throw 'DAO attachment not found.' }
                $reader = $child.Fields.Item('FileData')
                $saved = Join-Path $root 'dao-saved'
                $reader.SaveToFile($saved)
                try {
                    $original = (Get-FileHash -LiteralPath $file.source).Hash.ToLowerInvariant()
                    if ((Get-FileHash -LiteralPath $saved).Hash -ine $original) { throw 'DAO extraction differs from the original.' }
                } finally { [IO.File]::Delete($saved) }
                $meta = [ordered]@{}
                foreach ($name in 'FileName','FileType','FileFlags','FileTimeStamp','FileURL') {
                    $value = $child.Fields.Item($name).Value
                    $meta[$name] = $null
                    if ($value -isnot [DBNull]) { $meta[$name] = $value }
                }
                [ordered]@{
                    id=$file.id; label=$file.label; field=$file.field; metadata=$meta; originalSha256=$original
                    storageBytes=([byte[]]$reader.Value).Length; originalBytes=(Get-Item -LiteralPath $file.source).Length
                }
            } finally { $child.Close() }
        } finally { $record.Close() }
    }
})
ConvertTo-Json -InputObject $facts -Depth 6 | Set-Content -LiteralPath (Join-Path $root 'dao.json') -Encoding UTF8
