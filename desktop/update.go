package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"io"
	"net/http"
	"os"
	"strings"
	"time"
)

const (
	repoURL     = "https://github.com/Fracizz/agent-cli-x"
	maxDownload = 200 << 20
)

// Updater 更新免安装版自己：下载新 exe，校验后改名替换，再重新启动。
// 内嵌的 CLI 随之更新，因此桌面版和 CLI 只有这一条更新路径。
type Updater struct {
	base          string // 仓库地址，测试时指向本地服务
	current       string
	exe           string
	client        *http.Client
	beforeReplace func(version string) error
}

func newUpdater(current, exe string) *Updater {
	return &Updater{base: repoURL, current: current, exe: exe, client: &http.Client{Timeout: 15 * time.Minute}}
}

func updateAsset(version string) string {
	return "agent-cli-x-desktop-v" + version + "-x86_64-windows.exe"
}

// Check 返回比当前新、且带桌面版附件的正式版本；没有时返回空。
func (u *Updater) Check(ctx context.Context) (string, error) {
	// 与 CLI 一样读取跳转地址，不走有限流的 API
	noFollow := *u.client
	noFollow.CheckRedirect = func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	noFollow.Timeout = 20 * time.Second
	resp, err := do(ctx, &noFollow, http.MethodHead, u.base+"/releases/latest")
	if err != nil {
		return "", errf("检查更新失败，请确认能访问 GitHub")
	}
	resp.Body.Close()
	_, tag, _ := strings.Cut(resp.Header.Get("Location"), "/releases/tag/")
	latest := strings.TrimPrefix(tag, "v")
	cmp, ok := compareVersions(latest, u.current)
	if !ok {
		return "", errf("无法识别最新版本号")
	}
	if cmp <= 0 {
		return "", nil
	}
	// 该版本可能没有桌面版附件
	resp, err = do(ctx, &noFollow, http.MethodHead, u.assetURL(latest)+".sha256")
	if err != nil {
		return "", errf("检查更新失败，请确认能访问 GitHub")
	}
	resp.Body.Close()
	if resp.StatusCode >= 400 {
		return "", nil
	}
	return latest, nil
}

func (u *Updater) assetURL(version string) string {
	return u.base + "/releases/download/v" + version + "/" + updateAsset(version)
}

func do(ctx context.Context, c *http.Client, method, url string) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, method, url, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", "agent-cli-x")
	return c.Do(req)
}

func (u *Updater) fetch(ctx context.Context, url string, limit int64, progress func(done, total int64)) ([]byte, error) {
	resp, err := do(ctx, u.client, http.MethodGet, url)
	if err != nil {
		return nil, errf("下载失败：%w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, errf("下载失败：服务器返回 %d", resp.StatusCode)
	}
	var data []byte
	buf := make([]byte, 128<<10)
	for {
		n, err := resp.Body.Read(buf)
		data = append(data, buf[:n]...)
		if int64(len(data)) > limit {
			return nil, errf("下载失败：文件大小异常")
		}
		if progress != nil {
			progress(int64(len(data)), resp.ContentLength)
		}
		if err == io.EOF {
			return data, nil
		}
		if err != nil {
			return nil, errf("下载中断：%w", err)
		}
	}
}

// Apply 下载并替换当前 exe；调用方随后重新启动应用。
func (u *Updater) Apply(ctx context.Context, version string, progress func(done, total int64)) error {
	if cmp, ok := compareVersions(version, u.current); !ok || cmp <= 0 {
		return errf("版本已变化，请重新检查更新")
	}
	sum, err := u.fetch(ctx, u.assetURL(version)+".sha256", 4096, nil)
	if err != nil {
		return err
	}
	want, _, _ := strings.Cut(strings.TrimSpace(string(sum)), " ")
	if len(want) != 64 {
		return errf("校验文件格式不对，已取消更新")
	}
	data, err := u.fetch(ctx, u.assetURL(version), maxDownload, progress)
	if err != nil {
		return err
	}
	got := sha256.Sum256(data)
	if !strings.EqualFold(hex.EncodeToString(got[:]), want) {
		return errf("下载的文件校验不通过，已取消更新")
	}
	if u.beforeReplace != nil {
		if err := u.beforeReplace(version); err != nil {
			return err
		}
	}
	if err := replaceFile(u.exe, data); err != nil {
		if os.IsPermission(err) {
			return errf("没有权限替换 %s，请把程序移到自己的目录", u.exe)
		}
		return err
	}
	return nil
}
