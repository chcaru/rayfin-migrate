#requires -Version 5.1
param([ValidateSet('Schema', 'Publish', 'All')][string]$Case = 'All')
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\export\export.ps1') -DeadlineTicks 0
. (Join-Path $PSScriptRoot '..\export\package.ps1')
$FormsSources = $true

function Assert-CapturedSchema([string]$Folder) {
    $properties = @{ Precision = @{ Value = 12 }; Scale = @{ Value = 4 } }
    $cursor = [pscustomobject]@{ Fields = @(
        @{ Name = 'Label'; Type = 10; Size = 40 }
        @{ Name = 'Amount'; Type = 20; Size = 17; Properties = $properties }
    ); EOF = $false }
    $cursor | Add-Member ScriptMethod Close {}
    $definition = [pscustomobject]@{ Cursor = $cursor }
    $definition | Add-Member ScriptMethod OpenRecordset { $this.Cursor }
    $plan = @{ item = @{ id = 'q0001'; name = 'Rate%/Test'; result = $null } }
    $budget = @{ forms = [Collections.Generic.List[string]]::new(); formsBytes = 0L; remaining = 1MB }
    $findings = [Collections.Generic.List[object]]::new()
    Read-QueryResult $definition $plan $Folder $Folder $budget $findings 0
    if (!$plan.formsColumns -or $plan.item.result -or $findings[0].kind -ne 'resultTooLarge') {
        throw 'A stopped row capture must still retain its field list, without query rows.'
    }
    Add-FormsSource $plan $budget
    $entity = ("{$($budget.forms[0])}" | ConvertFrom-Json).'query:Rate%25%2FTest'
    if (($entity.columns.name -join ',') -cne 'Label,Amount' -or
        $entity.columns[0].size -ne 40 -or $entity.columns[1].type -ne 20 -or
        $entity.columns[1].precision -ne 12 -or $entity.columns[1].scale -ne 4) {
        throw 'The opted-in schema lost the escaped name, field order, size or Decimal shape.'
    }
    $budget.formsBytes = 8MB
    try { Add-FormsSource $plan $budget; throw 'A sidecar that exceeds 8 MiB was accepted.' }
    catch {
        if ($_.Exception.Message -cne 'The forms source record exceeds the byte limit.') { throw }
    }
    if ($budget.forms.Count -ne 1) { throw 'The oversized entry was staged.' }
    $budget.formsBytes = 0L
    Add-FormsSource @{ item = @{ name = 'Unread' }; reason = 'failed'; failure = @{ error = 3085 } } $budget
    $unread = ("{$($budget.forms[1])}" | ConvertFrom-Json).'query:Unread'
    if ($unread.columns -or $unread.notJudged -cne 'failed' -or $unread.engineErrorNumber -ne 3085) {
        throw 'An unread query must keep its reason and number without pretending it has fields.'
    }
    'Forms metadata: field order, Decimal shape, refused rows, and byte limit passed.'
}

function Assert-SafePublication([string]$Folder) {
    $oracle = [IO.Directory]::CreateDirectory((Join-Path $Folder 'oracle')).FullName
    $manifest = Join-Path $oracle 'oracle.json'
    $sidecar = Join-Path $Folder 'forms-sources.json'
    [IO.File]::WriteAllText("$manifest.pending", 'invented')
    try { $null = Complete-Export 0 $true $Folder $false }
    catch [IO.IOException] { }
    if ([IO.File]::Exists($manifest) -or [IO.File]::Exists($sidecar) -or
        -not [IO.File]::Exists("$manifest.pending")) {
        throw 'The complete oracle was published without its requested sidecar.'
    }
    [IO.File]::Delete("$manifest.pending")
    function Save-AccessPackage($State, [string]$Path) {
        [IO.File]::WriteAllText($Path, 'invented raw save')
        'Invented package saved.'
    }
    function Rewrite-SavedPackage($From, $To, $Counts) {
        if ([IO.File]::ReadAllText($From) -cne 'invented raw save') { throw 'Wrong save input.' }
        [IO.File]::WriteAllText($To, 'invented cleaned package')
    }
    $work = [IO.Directory]::CreateDirectory((Join-Path $Folder '.binding')).FullName
    $state = @{ folder = $Folder; work = $work; regional = @{ localeName = 'invented' }
        manifest = [ordered]@{}; findings = [Collections.Generic.List[object]]::new()
        budget = @{ remaining = 1024L; forms = @() } }
    Complete-AccessExport $state @{}
    $staged = [IO.File]::ReadAllText("$sidecar.pending")
    $record = $staged | ConvertFrom-Json
    $package = Join-Path $Folder 'package.accdt'
    $identity = Get-FileIdentity $package
    if ($record.version -ne 2 -or $record.packageSha256 -cne $identity.sha256) {
        throw 'The sidecar must bind version 2 to the final cleaned package.'
    }
    if (!$record.complete -or $record.regional.localeName -cne 'invented' -or
        $state.budget.remaining -ne (1024 - $identity.bytes - $script:Utf8.GetByteCount($staged))) {
        throw 'The sidecar was not staged or charged to the bundle budget.'
    }
    $stagedManifest = [IO.File]::ReadAllText("$manifest.pending")
    try { Write-FormsSources $state $identity.sha256; throw 'Existing staging was overwritten.' }
    catch [IO.IOException] { }
    [IO.File]::WriteAllText($sidecar, 'already exists')
    try { $null = Complete-Export 0 $true $Folder $false }
    catch [IO.IOException] { }
    if ([IO.File]::Exists($manifest) -or [IO.File]::ReadAllText($sidecar) -cne 'already exists') {
        throw 'An existing sidecar must not be overwritten or allow the manifest to appear.'
    }
    [IO.File]::Delete($sidecar)
    if ((Complete-Export 0 $true $Folder $false) -ne 0 -or
        [IO.File]::ReadAllText($sidecar) -cne $staged -or
        [IO.File]::ReadAllText($manifest) -cne $stagedManifest) {
        throw 'Successful cleanup did not promote the sidecar and manifest.'
    }
    'Forms publication: missing and blocked sidecars withheld the manifest; both files promoted on success.'
}

$target = Join-Path $PSScriptRoot '..\..\..\target'
$scratch = [IO.Directory]::CreateDirectory((Join-Path $target ('forms-sources-' + [guid]::NewGuid().ToString('N')))).FullName
try {
    if ($Case -in 'Schema', 'All') { Assert-CapturedSchema $scratch }
    if ($Case -in 'Publish', 'All') { Assert-SafePublication $scratch }
} finally { [IO.Directory]::Delete($scratch, $true) }
