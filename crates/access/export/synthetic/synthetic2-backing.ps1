function Get-Synthetic2BackingPath {
    'C:\synthetic\synthetic2-back.accdb'
}

function Invoke-Synthetic2Backing([scriptblock]$UseBacking) {
    $path = Get-Synthetic2BackingPath
    $directory = [IO.Path]::GetDirectoryName($path)
    if (Test-Path -LiteralPath $directory) { throw 'The fixed synthetic backing directory already exists.' }
    $created = New-Item -Path $directory -ItemType Directory -ErrorAction Stop
    try {
        Invoke-FixtureEngine $path $true {
            param($db)
            $db.Execute('CREATE TABLE Depot (DepotId AUTOINCREMENT CONSTRAINT pk_depot PRIMARY KEY, Town TEXT(40) NOT NULL)')
            $db.Execute("INSERT INTO Depot (Town) VALUES ('Aston')")
        }
        & $UseBacking $path
    } finally {
        [IO.File]::Delete($path)
        [IO.Directory]::Delete($created.FullName)
    }
}
