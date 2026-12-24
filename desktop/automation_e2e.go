//go:build e2e

package main

// 自动化测试：go build -tags e2e，并设置 MYGO_AUTOMATION=<socket 路径>。发布构建不包含。
import _ "github.com/egoist/mygo/plugins/automation"
