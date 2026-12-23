$script:RequestGuid = '[0-9A-Fa-f]{8}-(?:[0-9A-Fa-f]{4}-){3}[0-9A-Fa-f]{12}'
$script:PermanentPlainDeleteCodes = @('FeatureNotAvailable','UnsupportedItemType','TenantSwitchDisabled')

function Get-RequestPath([string]$Path) {
    (($Path -split '/') | ForEach-Object {
        if ($_ -cin '', 'v1', 'operations', 'result', 'workspaces', 'items', 'sqlDatabases') { $_ } else { '<id>' }
    }) -join '/'
}

function Get-RequestHost([string]$Name) {
    $Name -replace $script:RequestGuid, '<id>' -replace '(?<=^|\.)[a-z0-9-]{25,}(?=\.|$)', '<id>'
}

function Get-RequestFault([Exception]$Exception) {
    $transient = $false
    $number = $null
    do {
        $cause = $Exception
        if ($cause -is [System.Data.SqlClient.SqlException]) { $number = $cause.Number }
        $transient = $transient -or ($cause -is [TimeoutException] -or $cause -is [OperationCanceledException] -or
            ($cause -is [Net.Sockets.SocketException] -and $cause.SocketErrorCode -in 'ConnectionReset','TimedOut','ConnectionAborted') -or
            ($cause -is [Net.Http.HttpIOException] -and $cause.HttpRequestError -eq 'ResponseEnded') -or
            ($cause -is [System.Data.SqlClient.SqlException] -and $cause.Number -in -2,10053,10054,10060))
        $Exception = $Exception.InnerException
    } while ($Exception)
    $message = $cause.Message -replace $script:RequestGuid, '<id>'
    # An arbitrary provider message can contain a bearer value, SQL text or a connection string.
    # Retain vetted transport sentences; do not try to find every possible secret in free text.
    if ($message -cnotmatch '\A(?:(?:The request|Operation <id>|The operation) (?:has )?timed out\.?|Unable to read data from the transport connection\.?|An existing connection was forcibly closed by the remote host\.?|Connection reset by peer\.?|The response ended prematurely\.?|The response did not contain JSON\.?|(?:Fabric|Publish) deadline exceeded\.|Publish stopped\.|Required Azure CLI sign-in or token request failed\.|DacFx publish failed: (?:(?:DAC|SQL):-?[0-9]{1,10}(?: (?:DAC|SQL):-?[0-9]{1,10})*)?)\z') {
        $message = '<redacted provider message>'
    }
    @{ type=$cause.GetType().FullName; message=$message; transient=$transient; sqlNumber=$number }
}

function Write-RequestFailure($Run, $Site, $Method, $HostName, $Path, $Status, $Fault, $Attempt, $Code) {
    & $Run.FailureJournal ([ordered]@{
        callSite=$Site; method=$Method; host=(Get-RequestHost $HostName); path=(Get-RequestPath $Path)
        status=$Status; exceptionType=$Fault.type; message=$Fault.message; attempt=$Attempt
        errorCode=$Code; sqlNumber=$Fault.sqlNumber
    })
}

function Get-FabricErrorCode([string]$Content) {
    try { $code = (ConvertFrom-Json -InputObject $Content -ErrorAction Stop).errorCode }
    catch { return }
    if ($code -isnot [string] -or !$code) { return }
    if ($code -cin $script:PermanentPlainDeleteCodes -or $code -cin 'InsufficientPrivileges','Unauthorized','Forbidden',
        'InvalidRequest','ItemNotFound','OperationNotFound','WorkspaceNotFound','TooManyRequests',
        'RequestTimeout','UnknownError','InvalidItemType','ItemDisplayNameAlreadyInUse','InsufficientWorkspaceRole',
        'CorruptedPayload','WorkspaceItemsLimitExceeded') { $code } else { '<unlisted code>' }
}

function Get-RetryWait($Headers, [int]$Attempt) {
    $seconds = [Math]::Pow(2, $Attempt - 1)
    $value = if ($Headers -is [Net.Http.Headers.HttpResponseHeaders]) { [string]$Headers.RetryAfter }
        elseif ($Headers) { $Headers['Retry-After'] | Select-Object -First 1 }
    $retrySeconds = 0L
    $retryDate = [DateTimeOffset]::MinValue
    if ([long]::TryParse($value, [ref]$retrySeconds)) { $seconds = [Math]::Max($seconds, $retrySeconds) }
    elseif ([DateTimeOffset]::TryParse($value, [Globalization.CultureInfo]::InvariantCulture,
            [Globalization.DateTimeStyles]::AssumeUniversal, [ref]$retryDate)) {
        $seconds = [Math]::Max($seconds, ($retryDate - [DateTimeOffset]::UtcNow).TotalSeconds)
    }
    [Math]::Ceiling($seconds)
}

function Invoke-FabricRequest($Run, [string]$Site, [string]$Method, [uri]$Uri, [int[]]$Accept,
    $Body, [int[]]$JsonStatus = @(), [int]$FirstAttempt = 1, [string[]]$RejectCodes = @()) {
    $readRetries = 0
    for ($attempt = $FirstAttempt; ; $attempt++) {
        $status = $headers = $fault = $code = $null
        try {
            $reply = & $Run.Api $Method $Uri.AbsoluteUri $Body
            $status = [int]$reply.StatusCode
            $headers = $reply.Headers
            if ($reply.Content -and ($RejectCodes.Count -or $status -notin $Accept)) {
                $code = Get-FabricErrorCode $reply.Content
            }
            if ($status -in $Accept -and (!$code -or $code -cnotin $RejectCodes)) {
                $json = if ($status -in $JsonStatus) {
                    $value = ConvertFrom-Json -InputObject $reply.Content -ErrorAction Stop
                    if ($null -eq $value) { throw [FormatException]::new('The response did not contain JSON.') }
                    $value
                }
                return @{ StatusCode=$status; Headers=$headers; Json=$json }
            }
        } catch {
            $fault = Get-RequestFault $_.Exception
            # A request can throw before Invoke-WebRequest loads the module that defines this type.
            $httpError = 'Microsoft.PowerShell.Commands.HttpResponseException' -as [type]
            if (!$status -and $httpError -and $_.Exception -is $httpError) {
                $status = [int]$_.Exception.Response.StatusCode
                $headers = $_.Exception.Response.Headers
            }
        }
        Write-RequestFailure $Run $Site $Method $Uri.IdnHost $Uri.AbsolutePath $status $fault $attempt $code
        $renewed = $false
        if ($status -eq 401 -and $Run.RenewFabric -and !$Run.FabricRenewalAttempted) {
            $Run.FabricRenewalAttempted = $true
            try { & $Run.RenewFabric; $renewed = $true }
            catch {
                Write-RequestFailure $Run renewFabricToken AUTH $Uri.IdnHost $Uri.AbsolutePath $null (Get-RequestFault $_.Exception) 1
            }
            if ($renewed -and $Method -ceq 'GET') { continue }
        }
        $transient = $fault.transient -or $status -eq 429 -or ($status -ge 500 -and $status -le 599)
        $delay = if ($transient -or $renewed) { Get-RetryWait $headers $attempt }
        if ($Method -ceq 'GET' -and $transient -and $readRetries -lt 3) {
            $readRetries++
            & $Run.RetryDelay $delay
            continue
        }
        $http = if ($status) { " (HTTP $status)" }
        $failure = [InvalidOperationException]::new("Fabric $Site failed$http. See private request receipt.")
        $failure.Data['status'] = $status
        $failure.Data['errorCode'] = $code
        if ($Site -ceq 'deleteItem') { $failure.Data['headers'] = $headers }
        $failure.Data['retryDelay'] = $delay
        $failure.Data['ambiguous'] = (!$status -or ($status -ge 500 -and $status -le 599) -or $status -in 201,202)
        throw $failure
    }
}

function Invoke-SqlRequest($Run, [string]$Site, [string]$Method, [string]$Server, [scriptblock]$Action,
    [switch]$RetryRead) {
    for ($attempt = 1; ; $attempt++) {
        try {
            # Buffer the result so a failed reader cannot leak partial results into its retry.
            $values = @(& $Action $attempt)
            return $values
        } catch {
            $fault = Get-RequestFault $_.Exception
            Write-RequestFailure $Run $Site $Method ($Server -split ',', 2)[0] '/sqlDatabases/<id>' $null $fault $attempt
            if (!$RetryRead -or !$fault.transient -or $attempt -ge 4) {
                throw "SQL $Site failed. See private request receipt."
            }
            & $Run.RetryDelay (Get-RetryWait $null $attempt)
        }
    }
}

function Invoke-OwnedPublish($Run, [string]$Id, [string]$Server, [string]$Site, [scriptblock]$Action) {
    try { Invoke-SqlRequest $Run $Site PUBLISH $Server $Action }
    catch {
        $publishError = $_
        # A present database does not establish whether DacFx applied some or all of the project.
        $state = 'unknown'
        try { $state = if (@(Get-Items $Run | Where-Object id -eq $Id).Count) { 'present' } else { 'absent' } }
        finally {
            if ($Run.PublishJournal) { & $Run.PublishJournal $Site $state }
            throw $publishError
        }
    }
}
