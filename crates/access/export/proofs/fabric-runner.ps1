#requires -Version 7.6
param([ValidateSet('All','TokenOutput','Codes','Expiry','Unauthorized','Cleanup','Stop','Paths')][string]$Proof = 'All')

$ErrorActionPreference = 'Stop'
$runnerPath = Join-Path $PSScriptRoot '..\verify-fabric.ps1'
. $runnerPath -Library

function Assert-Proof([bool]$Condition, [string]$Message) {
    if (!$Condition) { throw $Message }
}

$workspace = [guid]::NewGuid().ToString()
$owned = [guid]::NewGuid().ToString()
$fakeToken = 'invented-bearer-not-a-credential'
if ($Proof -in 'All','Codes') {
    $failures = [Collections.Generic.List[object]]::new()
    $run = @{ FailureJournal={ param($entry) $failures.Add($entry) } }
    foreach ($message in 'Fabric deadline exceeded.', 'Publish deadline exceeded.', 'DacFx publish failed: DAC:123 SQL:-2') {
        $run.Api = { throw [InvalidOperationException]::new($message) }
        try { $null = Invoke-FabricRequest $run pollOperation GET "https://api.fabric.microsoft.com/v1/operations/$owned" @(200) }
        catch { }
        Assert-Proof ($failures[-1].message -ceq $message) 'Runner deadlines and numeric publish codes must survive redaction.'
    }
    $run.Api = {
        @{ StatusCode=403; Content=(@{ errorCode='InsufficientPrivileges'; message="$fakeToken $owned" } | ConvertTo-Json) }
    }
    try { $null = Invoke-FabricRequest $run getItem GET "https://api.fabric.microsoft.com/v1/workspaces/$workspace/sqlDatabases/$owned" @(200) }
    catch { }
    Assert-Proof ($failures[-1].errorCode -ceq 'InsufficientPrivileges' -and
        ($failures | ConvertTo-Json) -notmatch "$fakeToken|$owned|$workspace") 'A denied Fabric call must preserve its known code, not its free text or ids.'
    $run.Api = { @{ StatusCode=400; Content=(@{ errorCode=$createCode } | ConvertTo-Json -Compress) } }
    foreach ($createCode in 'WorkspaceItemsLimitExceeded','InvalidItemType','ItemDisplayNameAlreadyInUse','CorruptedPayload') {
        try { $null = Invoke-FabricRequest $run createItem POST "https://api.fabric.microsoft.com/v1/workspaces/$workspace/sqlDatabases" @(201) }
        catch { }
        Assert-Proof ($failures[-1].errorCode -ceq $createCode) 'Documented create failure codes must be recorded.'
    }
    $run.Api = { @{ StatusCode=403; Content=(@{ errorCode=$fakeToken } | ConvertTo-Json) } }
    try { $null = Invoke-FabricRequest $run getItem GET "https://api.fabric.microsoft.com/v1/workspaces/$workspace/sqlDatabases/$owned" @(200) }
    catch { }
    Assert-Proof ($failures[-1].errorCode -ceq '<unlisted code>' -and
        $failures[-1].path -ceq '/v1/workspaces/<id>/sqlDatabases/<id>' -and ($failures | ConvertTo-Json) -notmatch $fakeToken) `
        'An unlisted provider code must be marked without exposing its raw value.'
    'Failure codes and deadlines: passed with stand-ins.'
}

if ($Proof -eq 'Codes') { return }

if ($Proof -in 'All','Paths') {
    & {
        function Invoke-ReadbackRunspace($Action, $Arguments) { $Arguments.Settings }
        Push-Location -LiteralPath $PSScriptRoot
        try {
            $WorkspaceFile = 'invented-workspace.json'
            $ReceiptDirectory = 'invented-receipts'
            $paths = Invoke-LiveReadback
            Assert-Proof ($paths.WorkspaceFile -ceq (Join-Path $PWD $WorkspaceFile) -and
                $paths.ReceiptDirectory -ceq (Join-Path $PWD $ReceiptDirectory)) `
                'Relative workspace and new receipt paths must follow the caller location.'
        } finally { Pop-Location }
    }
    'Paths: relative workspace and new receipt paths use the caller location.'
}
if ($Proof -eq 'Paths') { return }

if ($Proof -in 'All','Stop') {
    foreach ($phase in 'Work','Cleanup') {
        $state = @{
            started=[Threading.ManualResetEventSlim]::new()
            items=[ordered]@{}; deletes=[Collections.Generic.List[string]]::new()
            receipt=$null; workspace=$workspace; token=$fakeToken; phase=$phase
        }
        $outer = [powershell]::Create()
        $output = [System.Management.Automation.PSDataCollection[psobject]]::new()
        try {
            $null = $outer.AddScript({
                param($Path, $State)
                $ErrorActionPreference = 'Stop'
                . $Path -Library
                Invoke-ReadbackRunspace {
                    param($Path, $State, $Control)
                    . $Path -Library
                    $WorkspaceFile = 'invented-workspace.json'
                    $ReceiptDirectory = 'invented-receipts'
                    $Observe = $true
                    function Read-Json($Path) { @{ workspaceId=$State.workspace } }
                    function New-Item($ItemType, $Path) { @{ FullName=$Path } }
                    function Write-Receipt($Path, $Value) {
                        if ((Split-Path -Leaf $Path) -ceq 'cleanup.json') { $State.receipt = $Value }
                    }
                    function Get-Token($Resource) { @{ value=$State.token; expires=[DateTimeOffset]::UtcNow.AddHours(1) } }
                    $create = ${function:New-ScratchItem}
                    function New-ScratchItem($Run, $Name) {
                        $null = & $create $Run $Name
                        $null = & $create $Run "${Name}_second"
                        if ($State.phase -eq 'Work') {
                            $State.started.Set()
                            Start-Sleep -Seconds 8
                        }
                        throw 'stand-in first failure'
                    }
                    function Invoke-WebRequest {
                        param($Method,$Uri,$Body)
                        if ($Method -ceq 'POST') {
                            $item = @{ id=[guid]::NewGuid().ToString(); displayName=($Body | ConvertFrom-Json).displayName }
                            $State.items.Add($item.id, $item)
                            return @{ StatusCode=201; Content=($item | ConvertTo-Json -Compress) }
                        }
                        if ($Method -ceq 'DELETE') {
                            if ($State.phase -eq 'Cleanup' -and !$State.deletes.Count) {
                                $State.started.Set()
                                Start-Sleep -Milliseconds 800
                            }
                            $id = ($Uri -split '/')[-1]
                            if (!$State.items.Contains($id)) { throw 'Unexpected or repeated delete.' }
                            $State.deletes.Add($id)
                            $State.items.Remove($id)
                            return @{ StatusCode=204 }
                        }
                        @{ StatusCode=200; Content=(ConvertTo-Json -InputObject @{ value=@($State.items.Values) } -Compress) }
                    }
                    $arguments = if ($Control) { @{ Control=$Control } } else { @{} }
                    'stand-in progress'
                    Invoke-FabricRun @arguments
                } @{ Path=$Path; State=$State }
            }.ToString()).AddArgument($runnerPath).AddArgument($state)
            $running = $outer.BeginInvoke[psobject,psobject]($null,$output)
            Assert-Proof ($state.started.Wait(5000)) "Stop stand-in did not reach $phase."
            $progress = [Diagnostics.Stopwatch]::StartNew()
            while (!$output.Count -and $progress.ElapsedMilliseconds -lt 400) { Start-Sleep -Milliseconds 20 }
            $beforeStop = $output.Count
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $outer.Stop()
            $clock.Stop()
            Assert-Proof ($clock.Elapsed.TotalSeconds -lt 3 -and $beforeStop -gt 0) `
                "Stopping $phase took $($clock.Elapsed.TotalSeconds.ToString('0.00'))s, with $beforeStop progress lines before stop."
            Assert-Proof ($state.receipt.stopped -and $state.receipt.verified -and $state.receipt.remaining -eq 0 -and
                $state.receipt.owned -eq 2 -and $state.deletes.Count -eq 2 -and !$state.items.Count) `
                "Stopping $phase must verify cleanup and delete each recorded item exactly once."
            if ($phase -eq 'Cleanup') {
                Assert-Proof ($state.receipt.primaryError -ceq 'stand-in first failure') 'Stopping cleanup must preserve the first failure.'
            }
            "Stop during ${phase}: $($clock.Elapsed.TotalSeconds.ToString('0.00'))s, $beforeStop earlier progress line(s), two recorded deletes and zero remaining."
        } finally { $outer.Dispose(); $state.started.Dispose() }
    }
}
if ($Proof -eq 'Stop') { return }

if ($Proof -in 'All','TokenOutput') {
    $capturedErrors = @()
    $errorStreams = @(& {
        [CmdletBinding()]param()
        try {
            Invoke-ReadbackRunspace {
                param($Path, $Secret)
                . $Path -Library
                $run = @{
                    Api={ throw [InvalidOperationException]::new($Secret) }
                    FailureJournal={ param($entry) $entry | ConvertTo-Json -Compress }
                }
                Invoke-FabricRequest $run getItem GET 'https://api.fabric.microsoft.com/v1/workspaces' @(200)
            } @{ Path=$runnerPath; Secret=$fakeToken }
        } catch { $_.Exception.Message }
    } -ErrorVariable capturedErrors -Debug -Verbose *>&1)
    Assert-Proof (($errorStreams -join "`n") -match 'Fabric getItem failed' -and
        "$errorStreams $($capturedErrors.Exception.Message -join ' ')" -notmatch $fakeToken) `
        'Neither a caller ErrorVariable nor its output streams may collect raw provider errors.'
    'ErrorVariable: isolated raw provider errors with a stand-in.'
}

$scenario = @{}
$case = @{ name='invented' }
$WorkspaceFile = 'invented-workspace.json'
$ReceiptDirectory = 'invented-receipts'
$WorkSeconds = 1200
$Observe = $false

function Read-Json($Path) { @{ workspaceId=$workspace } }
function New-Item($ItemType, $Path) { @{ FullName=$Path } }
function Start-Sleep($Seconds) {}
function Write-Receipt($Path, $Value) {
    $scenario.receipts[$Path.Split('\')[-1]] = $Value | ConvertTo-Json -Depth 20 -Compress
}
function Get-Token($Resource) {
    if ($Resource -eq 'https://api.fabric.microsoft.com') { $scenario.tokens++ }
    $life = if ($scenario.mode -eq 'Expiry' -and $scenario.tokens -eq 1) { 1 } else { 3600 }
    if ($scenario.mode -eq 'RenewalFailure' -and $scenario.tokens -eq 2) {
        throw 'Required Azure CLI sign-in or token request failed.'
    }
    [pscustomobject]@{
        value="$fakeToken-$($scenario.tokens)"
        expires=[DateTimeOffset]::UtcNow.AddSeconds($life)
    }
}
function Invoke-WebRequest {
    [CmdletBinding()]
    param($Method,$Uri,$Headers,$Authentication,$Token,$MaximumRedirection,$MaximumRetryCount,
          $ConnectionTimeoutSeconds,$OperationTimeoutSeconds,[switch]$SkipHttpErrorCheck,$ContentType,$Body)
    if ($Headers) { Write-Debug "Authorization: $($Headers.Authorization)" }
    if ($Token) { Write-Debug "Bearer: $([Net.NetworkCredential]::new('', $Token).Password)" }
    Write-Verbose 'Simulated transport.'
    if (!$scenario.posts -and $Method -eq 'GET') {
        $scenario.initialTokenWasFresh = $Token -is [securestring] -and
            [Net.NetworkCredential]::new('', $Token).Password -ceq "$fakeToken-2"
    }
    switch ($Method) {
        POST {
            $scenario.posts++
            $scenario.name = (ConvertFrom-Json $Body).displayName
            $scenario.exists = $true
            return @{ StatusCode=201; Content=(@{ id=$owned; displayName=$scenario.name } | ConvertTo-Json) }
        }
        DELETE {
            $scenario.deletes++
            Assert-Proof ($Uri.EndsWith("/$owned")) 'Cleanup may delete only the recorded id.'
            if ($scenario.mode -in 'Cleanup','ListFailure','ListIncomplete') { return @{ StatusCode=403 } }
            $scenario.exists = $false
            return @{ StatusCode=204 }
        }
    }
    if ($Uri.EndsWith("/$owned")) {
        $scenario.gets++
        if ($scenario.mode -in 'Unauthorized','RenewalFailure','RenewalSuccess' -and
            ($scenario.gets -eq 1 -or ($scenario.mode -eq 'Unauthorized' -and $scenario.gets -eq 2))) {
            return @{ StatusCode=401 }
        }
        if ($scenario.mode -in 'Cleanup','ListFailure','ListIncomplete') { $scenario.clock.Elapsed.TotalSeconds = 1500 }
        return @{ StatusCode=200; Content='{}' }
    }
    if ($scenario.mode -eq 'ListFailure' -and $scenario.deletes) { return @{ StatusCode=403 } }
    if ($scenario.mode -eq 'ListIncomplete' -and $scenario.deletes) { return @{ StatusCode=200; Content='{}' } }
    $items = if ($scenario.exists) { @{ id=$owned; displayName=$scenario.name } }
    @{ StatusCode=200; Content=(@{ value=@($items) } | ConvertTo-Json -Depth 4) }
}

foreach ($mode in 'TokenOutput','Expiry','Unauthorized','RenewalSuccess','RenewalFailure','Cleanup','ListFailure','ListIncomplete') {
    $group = switch -Regex ($mode) { '^Renewal' { 'Unauthorized' } '^List' { 'Cleanup' } default { $mode } }
    if ($Proof -notin 'All',$group) { continue }
    $scenario = @{
        mode=$mode; tokens=0; posts=0; gets=0; deletes=0; exists=$false; receipts=@{}
        clock=@{ Elapsed=@{ TotalSeconds=0 } }
    }
    $output = @(& {
        [CmdletBinding()]param()
        try { Invoke-FabricRun @($case) $null -Clock $scenario.clock }
        catch { $_.Exception.Message }
    } -Debug -Verbose *>&1)
    $text = $output -join "`n"
    if ($mode -eq 'TokenOutput') {
        Assert-Proof ($scenario.posts -eq 1 -and $scenario.deletes -eq 1 -and
            "$text $($scenario.receipts.Values -join ' ')" -notmatch $fakeToken) 'The bearer must not appear on any stream or in a receipt with Debug and Verbose enabled.'
        Assert-Proof ($scenario.name -cmatch '^rfm_access_readback_[0-9a-f]{32}_invented$') 'Scratch names must identify the readback run.'
    }
    if ($mode -eq 'Expiry') {
        Assert-Proof ($scenario.tokens -eq 2 -and $scenario.initialTokenWasFresh -and $scenario.posts -eq 1 -and
            $scenario.deletes -eq 1) 'A near-expiry bearer must renew before use, without a second create.'
    }
    if ($group -eq 'Unauthorized') {
        $expectedGets = if ($mode -eq 'RenewalFailure') { 1 } else { 2 }
        $expectedError = if ($mode -eq 'RenewalSuccess') { 'Fabric did not supply an expected SQL endpoint.' } else { 'HTTP 401' }
        Assert-Proof ($scenario.tokens -eq 2 -and $scenario.gets -eq $expectedGets -and
            $scenario.posts -eq 1 -and $scenario.deletes -eq 1 -and !$scenario.exists -and $text.Contains($expectedError)) `
            'The first 401 triggers only one renewal; a late auth failure must still attempt owned cleanup.'
    }
    if ($group -eq 'Cleanup') {
        $cleanup = if ($scenario.receipts['cleanup.json']) { $scenario.receipts['cleanup.json'] | ConvertFrom-Json }
        Assert-Proof ($scenario.deletes -eq 1 -and $text.StartsWith('Fabric did not supply an expected SQL endpoint.') -and
            $text.Contains($owned) -and $cleanup.remainingIds -contains $owned -and $cleanup.faults.Count -gt 0) `
            "An overrun must send deletes and preserve the primary failure and remaining recorded id even when verification fails (deletes: $($scenario.deletes))."
    }
    "${mode}: passed with stand-ins."
}
