[CmdletBinding()]
param(
    [string]$RootPath = (Join-Path $PSScriptRoot '..'),
    [string]$OutputPath = 'project-content.md'
)

$root = (Resolve-Path -LiteralPath $RootPath).Path
if ([IO.Path]::IsPathRooted($OutputPath)) {
    $output = [IO.Path]::GetFullPath($OutputPath)
}
else {
    $output = [IO.Path]::GetFullPath((Join-Path $root $OutputPath))
}

$excludedDirectories = @(
    '.git', '.cache', '.next', '.nuxt', '.turbo',
    'artifacts', 'bin', 'build', 'coverage', 'dist', 'node_modules',
    'obj', 'out', 'target', 'vendor'
)

$binaryExtensions = @(
    '.7z', '.a', '.avi', '.bmp', '.class', '.dll', '.dylib', '.exe',
    '.gif', '.gz', '.ico', '.jar', '.jpeg', '.jpg', '.lib', '.mp3',
    '.mp4', '.node', '.obj', '.pdf', '.pdb', '.png', '.so', '.vsix',
    '.wasm', '.webm', '.webp', '.zip'
)

function Get-ProjectFiles {
    param([string]$DirectoryPath)

    foreach ($item in Get-ChildItem -LiteralPath $DirectoryPath -Force) {
        if ($item.PSIsContainer) {
            if (
                $item.Name -notin $excludedDirectories -and
                ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0
            ) {
                Get-ProjectFiles -DirectoryPath $item.FullName
            }
        }
        elseif (
            $item.FullName -ne $output -and
            $item.Extension -notin $binaryExtensions -and
            $item.Name -notin @('.DS_Store', 'Thumbs.db')
        ) {
            $item
        }
    }
}

$markdown = [Text.StringBuilder]::new()
$files = @(Get-ProjectFiles -DirectoryPath $root | Sort-Object FullName)

foreach ($file in $files) {
    $relativePath = [IO.Path]::GetRelativePath($root, $file.FullName).Replace('\', '/')
    $content = [IO.File]::ReadAllText($file.FullName)
    $fenceLength = 3

    foreach ($match in [regex]::Matches($content, '`+')) {
        if ($match.Length -ge $fenceLength) {
            $fenceLength = $match.Length + 1
        }
    }

    $fence = '`' * $fenceLength
    [void]$markdown.AppendLine("## $relativePath")
    [void]$markdown.AppendLine()
    [void]$markdown.AppendLine($fence)
    [void]$markdown.AppendLine($content)
    [void]$markdown.AppendLine($fence)
    [void]$markdown.AppendLine()
}

$outputDirectory = Split-Path -Parent $output
[void][IO.Directory]::CreateDirectory($outputDirectory)
[IO.File]::WriteAllText($output, $markdown.ToString(), [Text.UTF8Encoding]::new($false))
Write-Output "Exported $($files.Count) files to $output"