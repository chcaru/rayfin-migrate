#requires -Version 7.6
param([ValidateSet('All','TokenOutput','Codes','Expiry','Unauthorized','Cleanup','Stop','Paths',
    'StopBoundary','InFlight','StopConsole','StopConsoleFault','StopCancelFault','StopCreate','Rollback','PublishDeadline',
    'DeleteModes')][string]$Proof = 'All',
    [switch]$InjectMissingCancellation, [switch]$InjectWrongStopTarget)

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
    foreach ($message in 'Fabric deadline exceeded.', 'Publish deadline exceeded.', 'Publish stopped.', 'DacFx publish failed: DAC:123 SQL:-2') {
        $run.Api = { throw [InvalidOperationException]::new($message) }
        $caught = $null
        try { $null = Invoke-FabricRequest $run pollOperation GET "https://api.fabric.microsoft.com/v1/operations/$owned" @(200) }
        catch { $caught = $_ }
        Assert-Proof ($failures[-1].message -ceq $message) `
            "Runner deadlines and numeric publish codes must survive redaction. Expected '$message'; recorded '$($failures[-1].message)'; caught '$($caught.Exception.Message)'."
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

if ($Proof -in 'All','DeleteModes') {
    foreach ($hardFailure in @(
        @{ status=400; code='FeatureNotAvailable' }
        @{ status=403; code='UnsupportedItemType' }
        @{ status=404; code='TenantSwitchDisabled' }
        @{ status=403; code='InsufficientWorkspaceRole' }
        $null
    )) {
        $operation = [guid]::NewGuid().ToString()
        $probe = @{ exists=$true; requests=@(); polls=0; operation=$operation }
        $service = @{
            Base="https://api.fabric.microsoft.com/v1/workspaces/$workspace"
            Pending=@(); Owned=[ordered]@{ invented=$owned }; Delay={}; RetryDelay={}; FailureJournal={}
            Api={
                param($method,$path)
                $uri = [uri]$path
                if ($method -eq 'DELETE') {
                    $probe.requests += $uri.AbsolutePath + $uri.Query
                    if ($uri.Query -ceq '?hardDelete=true') {
                        if ($hardFailure) {
                            return @{ StatusCode=$hardFailure.status; Content=(@{ errorCode=$hardFailure.code } | ConvertTo-Json -Compress) }
                        }
                        return @{ StatusCode=202; Headers=@{ Location="https://api.fabric.microsoft.com/v1/operations/$($probe.operation)" } }
                    }
                    $probe.exists = $false
                    return @{ StatusCode=204 }
                }
                if ($uri.AbsolutePath.EndsWith("/operations/$($probe.operation)")) {
                    $probe.polls++
                    $probe.exists = $false
                    return @{ StatusCode=200; Content='{"status":"Succeeded"}' }
                }
                $items = if ($probe.exists) { @{ id=$owned; displayName='invented' } }
                @{ StatusCode=200; Content=(@{ value=@($items | Where-Object { $_ }) } | ConvertTo-Json -Compress) }
            }
        }
        $cleanup = try { Remove-OwnedItems $service }
            catch {
                if (!$_.Exception.Data['cleanup']) { throw }
                $_.Exception.Data['cleanup']
            }
        Assert-Proof ($probe.requests[0].EndsWith("/items/${owned}?hardDelete=true")) 'Cleanup must ask to hard-delete its owned item first.'
        Assert-Proof ($cleanup.verified -and $cleanup.remaining -eq 0 -and !$cleanup.faults.Count) `
            "Cleanup must verify absence from the active list after hard delete response '$($hardFailure.code)'."
        if ($hardFailure) {
            $roleDenied = $hardFailure.code -ceq 'InsufficientWorkspaceRole'
            $mode = if ($roleDenied) { 'plainRecoverable' } else { 'plainPermanent' }
            $wording = if ($roleDenied) { 'deleted from the list; recoverable until the retention period ends' }
                else { 'permanently removed by plain delete' }
            Assert-Proof ($probe.requests.Count -eq 2 -and $probe.requests[1] -clike "*/sqlDatabases/$owned" -and
                $cleanup.deleteCalls[0].status -eq $hardFailure.status -and $cleanup.deleteCalls[1].status -eq 204 -and
                $cleanup.deleteCalls[1].mode -ceq $mode -and $cleanup.message.Contains($wording) -and
                ($roleDenied -or $cleanup.message -cnotmatch 'recoverable')) `
                "Record both delete calls and report the correct mode after '$($hardFailure.code)'."
        } else {
            Assert-Proof ($probe.requests.Count -eq 1 -and $probe.polls -eq 1 -and
                $cleanup.deleteCalls[0].status -eq 202 -and $cleanup.deleteCalls[0].operation -ceq $operation -and
                $cleanup.deleteCalls[0].mode -ceq 'hard' -and $cleanup.message.Contains('hard delete')) `
                'Record the accepted hard delete and verify its operation reached terminal success.'
        }
    }
    'Delete modes: hard-delete operation and recoverable and permanent plain deletes passed with stand-ins.'
}
if ($Proof -eq 'DeleteModes') { return }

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

if ($Proof -in 'All','Stop','StopBoundary','InFlight','StopConsole','StopConsoleFault','StopCancelFault','StopCreate') {
    $phases = switch ($Proof) {
        StopBoundary { 'Boundary' }
        InFlight { 'InFlight' }
        StopConsole { 'Console' }
        StopConsoleFault { 'ConsoleFault' }
        StopCancelFault { 'CancelFault' }
        StopCreate { 'Create' }
        Stop { 'Work'; 'Cleanup' }
        All { 'Work'; 'Cleanup'; 'Boundary'; 'InFlight'; 'Console'; 'ConsoleFault'; 'CancelFault'; 'Create' }
    }
    if ('CancelFault' -in $phases -and !('RunnerProofCancellation' -as [type])) {
        Add-Type @'
public static class RunnerProofCancellation {
    public static void Register(System.Threading.CancellationToken token) =>
        token.Register(() => throw new System.InvalidOperationException("stand-in cancellation fault"));
}
'@
    }
    foreach ($phase in $phases) {
        $state = @{
            started=[Threading.ManualResetEventSlim]::new()
            items=[ordered]@{}; deletes=[Collections.Generic.List[string]]::new()
            warnings=[Collections.Generic.List[string]]::new()
            journal=$null; receipt=$null; workspace=$workspace; token=$fakeToken; phase=$phase
            omitCancel=$InjectMissingCancellation -and $phase -eq 'InFlight'
            wrongTarget=$InjectWrongStopTarget -and $phase -eq 'Boundary'
        }
        $outer = [powershell]::Create()
        $output = [System.Management.Automation.PSDataCollection[psobject]]::new()
        try {
            $null = $outer.AddScript({
                param($Path, $State)
                $ErrorActionPreference = 'Stop'
                . $Path -Library
                if ($State.omitCancel) {
                    $source = ${function:Invoke-ReadbackRunspace}.ToString()
                    $mutant = $source.Replace('$control.Cancellation.Cancel()', '$null = $control.Cancellation')
                    if ($mutant -ceq $source) { throw 'Cancellation injection did not match.' }
                    ${function:Invoke-ReadbackRunspace} = [scriptblock]::Create($mutant)
                }
                if ($State.phase -eq 'Boundary') {
                    $source = ${function:Invoke-ReadbackRunspace}.ToString()
                    $probe = $source.Replace('$workToStop.BeginStop($null,$null)',
                        '$($State.stopsWork = [object]::ReferenceEquals($workToStop, $control.Worker); $workToStop.BeginStop($null,$null))')
                    if ($probe -ceq $source) { throw 'Stop target probe did not match.' }
                    if ($State.wrongTarget) {
                        $mutant = $probe.Replace('$workToStop = $control.Worker', '$workToStop = $worker')
                        if ($mutant -ceq $probe) { throw 'Wrong stop target injection did not match.' }
                        $probe = $mutant
                    }
                    ${function:Invoke-ReadbackRunspace} = [scriptblock]::Create($probe)
                }
                function Write-ReadbackStop([string]$Message) {
                    if ($State.phase -eq 'ConsoleFault' -and !$State.consoleFault) {
                        $State.consoleFault = $true
                        throw 'stand-in console write fault'
                    }
                    $State.warnings.Add($Message)
                }
                $action = {
                    param($Path, $State, $Control)
                    . $Path -Library
                    $WorkspaceFile = 'invented-workspace.json'
                    $ReceiptDirectory = 'invented-receipts'
                    $Observe = $true
                    function Read-Json($Path) { @{ workspaceId=$State.workspace } }
                    function New-Item($ItemType, $Path) { @{ FullName=$Path } }
                    $fixture = $State
                    function Write-Receipt($Path, $Value) {
                        switch ((Split-Path -Leaf $Path)) {
                            'ownership.json' {
                                $fixture.journal = @($Value.owned.Values)
                                $fixture.pending = @($Value.pending)
                            }
                            'cleanup.json' { $fixture.receipt = $Value }
                        }
                    }
                    function Get-Token($Resource) { @{ value=$State.token; expires=[DateTimeOffset]::UtcNow.AddHours(1) } }
                    $createItem = ${function:New-ScratchItem}
                    function New-ScratchItem($Run, $Name) {
                        $null = & $createItem $Run $Name
                        $null = & $createItem $Run "${Name}_second"
                        if ($State.phase -eq 'CancelFault') { [RunnerProofCancellation]::Register($Run.Cancellation) }
                        if ($State.phase -in 'Work','Console','ConsoleFault','Boundary','CancelFault') {
                            $State.started.Set()
                            Start-Sleep -Seconds 8
                        }
                        if ($State.phase -eq 'InFlight') {
                            $State.inFlight = [Threading.Tasks.Task]::Delay(8000, $Run.Cancellation)
                            $State.started.Set()
                            $State.inFlight.GetAwaiter().GetResult()
                        }
                        throw 'stand-in first failure'
                    }
                    function Start-Sleep($Seconds, $Milliseconds) {
                        if ($State.phase -eq 'Create' -and $Seconds -eq 2) { return }
                        if ($Seconds) { Microsoft.PowerShell.Utility\Start-Sleep -Seconds $Seconds }
                        else { Microsoft.PowerShell.Utility\Start-Sleep -Milliseconds $Milliseconds }
                    }
                    function Invoke-WebRequest {
                        param($Method,$Uri,$Body)
                        if ($Method -ceq 'POST') {
                            $item = @{ id=[guid]::NewGuid().ToString(); displayName=($Body | ConvertFrom-Json).displayName }
                            $State.items.Add($item.id, $item)
                            if ($State.phase -eq 'Create') {
                                $State.started.Set()
                                Start-Sleep -Seconds 8
                            }
                            return @{ StatusCode=201; Content=($item | ConvertTo-Json -Compress) }
                        }
                        if ($Method -ceq 'DELETE') {
                            if ($State.phase -eq 'Console') { $State.deleteFailed = $true; return @{ StatusCode=403 } }
                            if ($State.phase -in 'Boundary','CancelFault') { Start-Sleep -Milliseconds 400 }
                            if ($State.phase -eq 'Cleanup' -and !$State.deletes.Count) {
                                $State.started.Set()
                                Start-Sleep -Milliseconds 800
                            }
                            $id = (([uri]$Uri).AbsolutePath -split '/')[-1]
                            if (!$State.items.Contains($id)) { throw 'Unexpected or repeated delete.' }
                            $State.deletes.Add($id)
                            $State.items.Remove($id)
                            return @{ StatusCode=204 }
                        }
                        if ($State.deleteFailed) { return @{ StatusCode=403 } }
                        $visible = if ($State.phase -ne 'Create') { $State.items.Values }
                        @{ StatusCode=200; Content=(ConvertTo-Json -InputObject @{ value=@($visible | Where-Object { $_ }) } -Compress) }
                    }
                    $arguments = if ($Control) { @{ Control=$Control } } else { @{} }
                    'stand-in progress'
                    Invoke-FabricRun @arguments
                }
                Invoke-ReadbackRunspace $action @{ Path=$Path; State=$State }
            }.ToString()).AddArgument($runnerPath).AddArgument($state)
            $running = $outer.BeginInvoke[psobject,psobject]($null,$output)
            Assert-Proof ($state.started.Wait(5000)) "Stop stand-in did not reach ${phase}: $($outer.InvocationStateInfo.Reason.Message)"
            $progress = [Diagnostics.Stopwatch]::StartNew()
            while (!$output.Count -and $progress.ElapsedMilliseconds -lt 400) { Start-Sleep -Milliseconds 20 }
            $beforeStop = $output.Count
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $outer.Stop()
            $clock.Stop()
            $text = $state.warnings -join "`n"
            if ($phase -eq 'Create') {
                Assert-Proof ($state.pending.Count -eq 1 -and !$state.journal.Count -and $state.items.Count -eq 1 -and
                    !$state.deletes.Count -and $state.receipt.createInFlightAtStop -and $state.receipt.unconfirmedCreates -eq 1 -and
                    $text -match 'Create was in flight at stop' -and $text -match '1 unconfirmed create') `
                    'An interrupted create with no recorded ID must be visible in the stop console and cleanup receipt.'
                'Stop Create: one in-flight create and no recorded ID; the possible leftover was reported without deleting by name.'
                continue
            }
            Assert-Proof ($state.journal.Count -eq 2) 'The two recorded ownership IDs must survive the stop.'
            if ($phase -eq 'Boundary') {
                Assert-Proof $state.stopsWork 'The caller must stop the nested work pipeline, not the cleanup runspace.'
            }
            if ($phase -eq 'InFlight') {
                Assert-Proof $state.inFlight.IsCanceled 'Stop must cancel the in-flight task, not just stop its PowerShell pipeline.'
            }
            if ($phase -eq 'Console') {
                Assert-Proof ($text -match 'Stop requested' -and $text -match 'cleanup\.json' -and
                    $text -match '2 recorded (item|ID)' -and $state.receipt.remainingIds.Count -eq 2 -and
                    !@($state.journal | Where-Object { $_ -notin $state.receipt.remainingIds }).Count -and
                    $text -notmatch $fakeToken) 'The stop console must report both the request and two outstanding IDs by receipt.'
            } else {
                Assert-Proof ($state.receipt.stopped -and $state.receipt.verified -and $state.receipt.remaining -eq 0 -and
                    $state.receipt.owned -eq 2 -and $state.deletes.Count -eq 2 -and !$state.items.Count -and
                    !@($state.journal | Where-Object { $_ -notin $state.deletes }).Count) `
                    "Stopping $phase must verify cleanup and delete each recorded item exactly once."
            }
            if ($phase -eq 'CancelFault') {
                Assert-Proof ($text -match 'Stop signaling failed' -and $text -match 'Cleanup verified' -and
                    $text -notmatch 'stand-in cancellation fault') 'A cancellation fault must not suppress the final cleanup status or leak provider text.'
            }
            if ($phase -eq 'ConsoleFault') {
                Assert-Proof ($state.consoleFault -and $text -match 'Cleanup verified' -and
                    $text -notmatch 'stand-in console write fault') 'A failed console write must not mask the cleanup result.'
            }
            Assert-Proof ($clock.Elapsed.TotalSeconds -lt 3 -and $beforeStop -gt 0) `
                "Stopping $phase took $($clock.Elapsed.TotalSeconds.ToString('0.00'))s, with $beforeStop progress lines before stop."
            if ($phase -eq 'Cleanup') {
                Assert-Proof ($state.receipt.primaryError -ceq 'stand-in first failure') 'Stopping cleanup must preserve the first failure.'
            }
            $remaining = if ($state.receipt.verified) { $state.receipt.remaining } else { 'unverified' }
            "Stop ${phase}: $($clock.Elapsed.TotalSeconds.ToString('0.00'))s, two journaled IDs, remaining: $remaining."
        } finally {
            $outer.Dispose()
            $output.Dispose()
            $state.started.Dispose()
        }
    }
}
if ($Proof -in 'Stop','StopBoundary','InFlight','StopConsole','StopConsoleFault','StopCancelFault','StopCreate') { return }

if ($Proof -in 'All','Rollback') {
    & {
        . (Join-Path (Split-Path -Parent $runnerPath) 'fabric\checks.ps1')
        $receiptPath = 'invented-receipts'
        $txState = @{}
        $connection = [pscustomobject]@{ DataSource='invented' }
        $connection | Add-Member ScriptMethod Close {}
        function Open-ReadbackConnection($Run,$Connection) {}
        function Get-Token($Resource) { throw 'Unexpected real token path in rollback proof.' }
        function Invoke-SqlRequest($Run,$Site,$Method,$Server,$Action) {
            if ($Method -ne 'BEGIN') { return (& $Action) }
            $txState.comparingMutation = $false
            $tx = [pscustomobject]@{ State=$txState; Site=$Site }
            $tx | Add-Member ScriptMethod Rollback {
                $this.State.rollback++
                $this.State.comparingMutation = $false
                if ($this.Site -eq 'beginAutoNumber' -or $this.State.mutationFails) { throw 'stand-in rollback failure' }
            }
            $tx | Add-Member ScriptMethod Dispose { $this.State.disposals++ }
            $tx
        }
        function Write-Receipt($Path,$Value) {}
        function Compare-Tables($Case,$Read) {
            if (!$txState.comparingMutation) { return @{ matched=$true } }
            @{ matched=$false; tables=@(@{ name='Order Details'; differences=@(@{ missing=1 },@{ missing=-1 }) }) }
        }
        function Read-SqlChecked($Run,$Connection,$Tx,$Site,$Sql,[switch]$Mutation) {
            if ($Site -eq 'insertAutoNumber' -or ($Site -eq 'mutateRow' -and $txState.mutationFails)) {
                throw "stand-in first failure at $Site"
            }
            if ($Site -eq 'mutateRow') { $txState.comparingMutation = $true }
            1
        }
        foreach ($site in 'mutateRow','insertAutoNumber') {
            $txState = @{ rollback=0; disposals=0; mutationFails=$site -eq 'mutateRow' }
            $caught = try { Invoke-SyntheticChecks @{} @{ name='synthetic3' } $connection {} $receiptPath }
                catch { $_.Exception.Message }
            $expectedCount = if ($txState.mutationFails) { 1 } else { 4 }
            Assert-Proof ($caught -like "*stand-in first failure at $site*stand-in rollback failure*" -and
                $txState.rollback -eq $expectedCount -and $txState.disposals -eq $expectedCount) `
                "The first error at $site must precede rollback failure; all transactions must be disposed. Got: $caught"
        }
    }
    'Rollback: original mutation and AutoNumber failures both precede the rollback failure.'
}
if ($Proof -eq 'Rollback') { return }

if ($Proof -in 'All','PublishDeadline') {
    & (Join-Path $PSScriptRoot 'fabric-publish-deadline.ps1')
}
if ($Proof -eq 'PublishDeadline') { return }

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
            Assert-Proof (([uri]$Uri).AbsolutePath.EndsWith("/$owned")) 'Cleanup may delete only the recorded id.'
            if ($scenario.mode -in 'Cleanup','ListFailure','ListIncomplete') {
                return @{ StatusCode=403; Content='{"errorCode":"WorkspaceNotFound"}' }
            }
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
