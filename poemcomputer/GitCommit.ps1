# gitcomment.ps1 - 稳定精简版
$RepoUrl = "https://github.com/jensenli-cn/PoemAI.git"

# 1. 检查是否为 Git 仓库，不是则克隆
if (-not (Test-Path ".git")) {
    Write-Host "正在克隆仓库..." -ForegroundColor Cyan
    git clone $RepoUrl .
    if ($LASTEXITCODE -ne 0) {
        Write-Host "克隆失败，请检查网络。" -ForegroundColor Red
        exit 1
    }
}

# 2. 更新远程分支信息
git fetch --all --prune

# 3. 列出所有分支（本地+远程，去重）
$localBranches = git branch --format="%(refname:short)"
$remoteBranches = git branch -r --format="%(refname:short)" | ForEach-Object { $_ -replace '^origin/', '' }
$allBranches = ($localBranches + $remoteBranches) | Sort-Object -Unique

Write-Host "`n========== 所有分支 ==========" -ForegroundColor Yellow
$allBranches | ForEach-Object { Write-Host "  $_" }
Write-Host "==============================`n"

# 4. 输入分支名（如果为空则退出）
$targetBranch = Read-Host "请输入要提交到的分支名"
if ([string]::IsNullOrWhiteSpace($targetBranch)) {
    Write-Host "分支名不能为空，脚本退出。" -ForegroundColor Red
    exit 1
}

# 5. 切换或创建分支
if ($localBranches -contains $targetBranch) {
    git checkout $targetBranch
} elseif ($remoteBranches -contains $targetBranch) {
    git checkout -b $targetBranch "origin/$targetBranch"
} else {
    git checkout -b $targetBranch
}
if ($LASTEXITCODE -ne 0) {
    Write-Host "分支切换失败，请检查错误。" -ForegroundColor Red
    exit 1
}

# 6. 添加并提交
$commitMsg = Read-Host "请输入提交信息"
if ([string]::IsNullOrWhiteSpace($commitMsg)) {
    $commitMsg = "Auto commit at $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
}
git add .
git commit -m $commitMsg

# 7. 推送到远程
if ($remoteBranches -contains $targetBranch -or $localBranches -contains $targetBranch) {
    git push origin $targetBranch
} else {
    git push -u origin $targetBranch   # 新分支设置上游
}

if ($LASTEXITCODE -eq 0) {
    Write-Host "`操作成功！代码已提交到分支 '$targetBranch'" -ForegroundColor Green
} else {
    Write-Host "`发送失败，请检查网络或权限。" -ForegroundColor Red
}