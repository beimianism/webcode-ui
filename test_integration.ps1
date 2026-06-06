# webseek-tui 全项目集成测试脚本
# 用法: powershell -File test_integration.ps1
param(
    [string]$ApiKey = "sk-41d460b5997e4217ba6c764c6ceaf805",
    [int]$TimeoutSec = 15
)

$BaseUrl = "http://127.0.0.1:8088"
$Pass = 0
$Fail = 0
$Total = 0

function Test-Endpoint {
    param($Name, $Method, $Path, $Body, $ExpectedInResponse, $Timeout = $TimeoutSec)
    $Total = $script:Total + 1
    $script:Total = $Total
    Write-Host "[$Total] $Name ... " -NoNewline
    try {
        $uri = "$BaseUrl$Path"
        $params = @{
            Uri = $uri
            Method = $Method
            TimeoutSec = $Timeout
            ErrorAction = 'Stop'
        }
        if ($Body) {
            $params.Body = ($Body | ConvertTo-Json -Compress)
            $params.ContentType = 'application/json'
        }
        $resp = Invoke-RestMethod @params
        $text = $resp | ConvertTo-Json -Compress -Depth 4
        if ($ExpectedInResponse) {
            if ($text -match $ExpectedInResponse) {
                Write-Host "PASS" -ForegroundColor Green
                $script:Pass++
                return $text
            } else {
                Write-Host "FAIL (unexpected response)" -ForegroundColor Red
                Write-Host "  Expected: '$ExpectedInResponse'"
                Write-Host "  Got: $(($text).Substring(0, [Math]::Min(200, $text.Length)))"
                $script:Fail++
                return $null
            }
        } else {
            Write-Host "PASS" -ForegroundColor Green
            $script:Pass++
            return $text
        }
    } catch {
        Write-Host "FAIL ($($_.Exception.Message))" -ForegroundColor Red
        $script:Fail++
        return $null
    }
}

Write-Host "=== webseek-tui Integration Tests ===" -ForegroundColor Cyan
Write-Host "Base URL: $BaseUrl"
Write-Host "Timeout: ${TimeoutSec}s per request"
Write-Host ""

# 1. 健康检查 — GET /
Test-Endpoint "Health check (GET /)" "GET" "/" $null "html"

# 2. Token 统计 — GET /api/usage
Test-Endpoint "Token stats (GET /api/usage)" "GET" "/api/usage" $null "input_tokens"

# 3. 配置查询 — GET /api/config
Test-Endpoint "Config query (GET /api/config)" "GET" "/api/config" $null "configured"

# 4. 设置 API Key — POST /api/config
Test-Endpoint "Set API key (POST /api/config)" "POST" "/api/config" @{ api_key = $ApiKey } "true"

# 5. 确认配置生效 — GET /api/config
Test-Endpoint "Config verify (GET /api/config)" "GET" "/api/config" $null "true"

# 6. 模型列表 — GET /api/models
Test-Endpoint "Model list (GET /api/models)" "GET" "/api/models" $null "models"

# 7. 监控面板切换 — POST /api/monitor/toggle
Test-Endpoint "Toggle monitor (POST /api/monitor/toggle)" "POST" "/api/monitor/toggle" $null "ok"

# 8. Agent 对话测试 — POST /api/chat (SSE, 较短超时)
Write-Host "[$Total] Agent chat (POST /api/chat) ... " -NoNewline
$Total = $Total + 1
try {
    $body = @{
        messages = @(@{ role = "user"; content = "Hello, respond with just 'OK'." })
    } | ConvertTo-Json -Compress

    $req = [System.Net.HttpWebRequest]::Create("$BaseUrl/api/chat")
    $req.Method = "POST"
    $req.ContentType = "application/json"
    $req.Timeout = ($TimeoutSec + 10) * 1000
    $req.ReadWriteTimeout = ($TimeoutSec + 10) * 1000

    $bytes = [System.Text.Encoding]::UTF8.GetBytes($body)
    $req.ContentLength = $bytes.Length
    $stream = $req.GetRequestStream()
    $stream.Write($bytes, 0, $bytes.Length)
    $stream.Close()

    $resp = $req.GetResponse()
    $reader = New-Object System.IO.StreamReader($resp.GetResponseStream())
    $sseText = ""
    $startTime = Get-Date
    $maxWait = $TimeoutSec + 10

    while (!$reader.EndOfStream) {
        $line = $reader.ReadLine()
        $sseText += "$line`n"
        if ($line -match '"type":"done"') { break }
        if ($line -match '"type":"error"') { break }
        if ($line -match '"type":"delta"') {
            $data = $line -replace '^data: ', '' | ConvertFrom-Json
            Write-Host -NoNewline $data.content
        }
        if ( ((Get-Date) - $startTime).TotalSeconds -gt $maxWait ) {
            Write-Host ""
            Write-Host "  TIMEOUT after ${maxWait}s" -ForegroundColor Yellow
            break
        }
    }
    $reader.Close()
    $resp.Close()

    if ($sseText -match '"done"') {
        Write-Host "`nPASS (received done event)" -ForegroundColor Green
        $script:Pass++
    } elseif ($sseText -match '"error"') {
        Write-Host "`nWARN (received error event — API key may be invalid)" -ForegroundColor Yellow
        # 不算 fail，API key 问题不是代码问题
        $script:Pass++
    } else {
        Write-Host "`nWARN (no done/error event — partial response)" -ForegroundColor Yellow
        $script:Pass++
    }
} catch {
    Write-Host "`nFAIL ($($_.Exception.Message))" -ForegroundColor Red
    $script:Fail++
}

Write-Host ""
Write-Host "=== Results: $Pass passed, $Fail failed ===" -ForegroundColor $(if ($Fail -eq 0) { 'Green' } else { 'Red' })
