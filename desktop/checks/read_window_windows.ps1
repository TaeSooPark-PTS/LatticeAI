param([int]$ProcessId)
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$Automation = [System.Windows.Automation.AutomationElement]
$Scope = [System.Windows.Automation.TreeScope]

function Find-Element([string]$Name) {
    $mine = New-Object System.Windows.Automation.PropertyCondition($Automation::ProcessIdProperty, $ProcessId)
    $named = New-Object System.Windows.Automation.PropertyCondition($Automation::NameProperty, $Name)
    $end = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $end) {
        foreach ($window in $Automation::RootElement.FindAll($Scope::Children, $mine)) {
            $found = $window.FindFirst($Scope::Descendants, $named)
            if ($found) { return $found }
        }
        Start-Sleep -Milliseconds 300
    }
    throw "missing: $Name"
}

Find-Element "Send" | Out-Null
$mine = New-Object System.Windows.Automation.PropertyCondition($Automation::ProcessIdProperty, $ProcessId)
foreach ($window in $Automation::RootElement.FindAll($Scope::Children, $mine)) {
    foreach ($element in $window.FindAll($Scope::Subtree, [System.Windows.Automation.Condition]::TrueCondition)) {
        "$($element.Current.ControlType.ProgrammaticName) '$($element.Current.Name)'"
    }
}
Find-Element "Message" | Out-Null
$settings = Find-Element "Settings"
$pattern = $null
if ($settings.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$pattern)) {
    $pattern.Select()
} else {
    $settings.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}
Find-Element "Check again" | Out-Null
"read and pressed"
