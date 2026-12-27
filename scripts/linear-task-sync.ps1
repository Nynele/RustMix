#Requires -Version 5.1
<#
.SYNOPSIS
    Deterministic (no-AI) Linear + GitHub task metadata helper for RustMix (team RMX).
.DESCRIPTION
    Applies project ("RustMix"), deterministic labels from title prefix, workflow status,
    Fibonacci estimate (0,1,2,3,5,8,13), and GitHub<->Linear links.
    When LINEAR_API_KEY is absent or -DryRun is set, prints the exact deterministic plan
    and never claims Linear was modified.
.EXAMPLE
    .\scripts\linear-task-sync.ps1 -Title "fix(device-manager): persist config" -GitHubIssue 33 -GitHubPr 34 -Status "In Review" -Estimate 3 -DryRun
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Title,

    [int]$GitHubIssue = 0,
    [int]$GitHubPr = 0,
    [string]$LinearId = "",

    [ValidateSet("Backlog", "Todo", "In Progress", "Blocked", "In Review", "Done")]
    [string]$Status = "In Progress",

    [ValidateSet(0, 1, 2, 3, 5, 8, 13)]
    [int]$Estimate = 2,

    [switch]$IsImprovement,
    [switch]$DryRun,
    [string]$TeamKey = "RMX",
    [string]$ProjectName = "RustMix",
    [string]$Repo = "Nynele/RustMix"
)

$ErrorActionPreference = "Stop"

# Deterministic prefix -> existing Linear label mapping (no AI).
$AllowedLabels = @(
    "Bug", "Feature", "Improvement", "Documentation",
    "Testing", "Refactor", "Performance", "Dependencies"
)

function Get-DeterministicLabels {
    param([string]$IssueTitle, [bool]$Improvement)
    $lower = $IssueTitle.Trim().ToLowerInvariant()
    $labels = New-Object System.Collections.Generic.List[string]

    if ($lower -match '^(fix|bug)(\(|:|\s|$)') { $labels.Add("Bug") }
    elseif ($lower -match '^(feat|feature)(\(|:|\s|$)') { $labels.Add("Feature") }
    elseif ($lower -match '^(docs|doc)(\(|:|\s|$)') { $labels.Add("Documentation") }
    elseif ($lower -match '^(test|tests)(\(|:|\s|$)') { $labels.Add("Testing") }
    elseif ($lower -match '^refactor(\(|:|\s|$)') { $labels.Add("Refactor") }
    elseif ($lower -match '^perf(\(|:|\s|$)') { $labels.Add("Performance") }
    elseif ($lower -match '^(deps|dependencias|chore\(deps\))(\(|:|\s|$)') { $labels.Add("Dependencies") }

    if ($Improvement -and -not $labels.Contains("Improvement")) {
        $labels.Add("Improvement")
    }
    if ($labels.Count -eq 0) {
        $labels.Add("Improvement")
    }
    return ($labels | Where-Object { $AllowedLabels -contains $_ } | Select-Object -Unique)
}

function Invoke-LinearGraphQL {
    param([string]$Query, [hashtable]$Variables = @{})
    $apiKey = $env:LINEAR_API_KEY
    if (-not $apiKey) {
        throw "LINEAR_API_KEY is not set."
    }
    $headers = @{
        "Authorization" = $apiKey
        "Content-Type"  = "application/json"
    }
    $body = @{ query = $Query; variables = $Variables } | ConvertTo-Json -Depth 10 -Compress
    $resp = Invoke-RestMethod -Uri "https://api.linear.app/graphql" -Method Post -Headers $headers -Body $body
    if ($resp.errors) {
        throw ("Linear GraphQL error: " + ($resp.errors | ConvertTo-Json -Compress))
    }
    return $resp.data
}

$Labels = @(Get-DeterministicLabels -IssueTitle $Title -Improvement $IsImprovement.IsPresent)
$IssueUrl = if ($GitHubIssue -gt 0) { "https://github.com/$Repo/issues/$GitHubIssue" } else { "" }
$PrUrl = if ($GitHubPr -gt 0) { "https://github.com/$Repo/pull/$GitHubPr" } else { "" }
$FixesLine = if ($GitHubIssue -gt 0) { "Fixes #$GitHubIssue" } else { "" }

$Plan = [ordered]@{
    team         = $TeamKey
    project      = $ProjectName
    linearId     = if ($LinearId) { $LinearId } else { "(create or link existing)" }
    title        = $Title
    labels       = $Labels
    status       = $Status
    estimate     = $Estimate
    githubIssue  = $IssueUrl
    githubPr     = $PrUrl
    prKeyword    = $FixesLine
    applied      = $false
}

if ($DryRun -or -not $env:LINEAR_API_KEY) {
    if (-not $env:LINEAR_API_KEY -and -not $DryRun) {
        Write-Warning "LINEAR_API_KEY not set in this environment. No changes were applied to Linear."
    }
    $Plan | ConvertTo-Json -Depth 5
    exit 0
}

# Resolve Team, Project, WorkflowState, and Label IDs deterministically via Linear GraphQL API.
$MetaQuery = @'
query($teamKey: String!) {
  teams(filter: { key: { eq: $teamKey } }) {
    nodes {
      id
      key
      states { nodes { id name } }
      labels { nodes { id name } }
      projects { nodes { id name } }
    }
  }
}
'@
$Meta = Invoke-LinearGraphQL -Query $MetaQuery -Variables @{ teamKey = $TeamKey }
$Team = $Meta.teams.nodes | Select-Object -First 1
if (-not $Team) { throw "Linear team '$TeamKey' not found." }

$Project = $Team.projects.nodes | Where-Object { $_.name -eq $ProjectName } | Select-Object -First 1
$State = $Team.states.nodes | Where-Object { $_.name -eq $Status } | Select-Object -First 1
$LabelIds = @($Team.labels.nodes | Where-Object { $Labels -contains $_.name } | ForEach-Object { $_.id })

if (-not $Project) { throw "Project '$ProjectName' not found under team '$TeamKey'." }
if (-not $State) { throw "Workflow state '$Status' not found under team '$TeamKey'." }

if (-not $LinearId) {
    $DescLines = @()
    if ($IssueUrl) { $DescLines += "GitHub Issue: $IssueUrl" }
    if ($PrUrl) { $DescLines += "GitHub PR: $PrUrl" }
    $Desc = ($DescLines -join "`n")
    $CreateMutation = @'
mutation($input: IssueCreateInput!) {
  issueCreate(input: $input) {
    success
    issue { id identifier url }
  }
}
'@
    $InputObj = @{
        teamId    = $Team.id
        projectId = $Project.id
        stateId   = $State.id
        title     = $Title
        estimate  = $Estimate
        labelIds  = $LabelIds
    }
    if ($Desc) { $InputObj["description"] = $Desc }
    $Created = Invoke-LinearGraphQL -Query $CreateMutation -Variables @{ input = $InputObj }
    $Plan.linearId = $Created.issueCreate.issue.identifier
    $Plan["linearUrl"] = $Created.issueCreate.issue.url
    $IssueUuid = $Created.issueCreate.issue.id
} else {
    $LookupQuery = @'
query($id: String!) {
  issue(id: $id) { id identifier url }
}
'@
    $Found = Invoke-LinearGraphQL -Query $LookupQuery -Variables @{ id = $LinearId }
    $IssueUuid = $Found.issue.id
    $UpdateMutation = @'
mutation($id: String!, $input: IssueUpdateInput!) {
  issueUpdate(id: $id, input: $input) {
    success
    issue { id identifier url }
  }
}
'@
    $Updated = Invoke-LinearGraphQL -Query $UpdateMutation -Variables @{
        id    = $IssueUuid
        input = @{
            projectId = $Project.id
            stateId   = $State.id
            estimate  = $Estimate
            labelIds  = $LabelIds
        }
    }
    $Plan.linearId = $Updated.issueUpdate.issue.identifier
    $Plan["linearUrl"] = $Updated.issueUpdate.issue.url
}

# Attach GitHub issue & PR URLs if provided.
$AttachMutation = @'
mutation($input: AttachmentCreateInput!) {
  attachmentCreate(input: $input) { success }
}
'@
if ($IssueUrl) {
    $null = Invoke-LinearGraphQL -Query $AttachMutation -Variables @{
        input = @{ issueId = $IssueUuid; title = "GitHub Issue #$GitHubIssue"; url = $IssueUrl }
    }
}
if ($PrUrl) {
    $null = Invoke-LinearGraphQL -Query $AttachMutation -Variables @{
        input = @{ issueId = $IssueUuid; title = "GitHub PR #$GitHubPr"; url = $PrUrl }
    }
}

$Plan.applied = $true
$Plan | ConvertTo-Json -Depth 5
