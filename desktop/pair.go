package main

import (
	"net/netip"
	"regexp"
	"slices"
	"strings"
)

// Pairing 是配对命令里的内容。
type Pairing struct {
	Name        string `json:"name"`
	Addr        string `json:"addr"`
	Token       string `json:"token"`
	Fingerprint string `json:"fingerprint"`
	Fallback    string `json:"fallback,omitempty"`
}

// 剪贴板预填和 CLI 调用使用同一组候选。仅中继模式不能夹带直连地址。
func (p Pairing) command() string {
	cmd := "agent-cli-x peer add " + p.Name + " " + p.Addr + " --token " + p.Token
	if p.Fingerprint != "" {
		cmd += " --fingerprint " + p.Fingerprint
	}
	if p.Fallback != "" && p.Addr != "hub://" {
		cmd += " --fallback " + p.Fallback
	}
	return cmd
}

func (p Pairing) singleAddress(addr string) string {
	p.Addr, p.Fallback = addr, ""
	return p.command()
}

func (p Pairing) addArgs() []string {
	args := []string{"--json", "peer", "add", p.Name, p.Addr, "--token", "-", "--fingerprint", p.Fingerprint}
	if p.Fallback != "" && p.Addr != "hub://" {
		args = append(args, "--fallback="+p.Fallback)
	}
	return args
}

func checkPairTarget(list []Machine, name, previous string) error {
	for _, m := range list {
		if m.Name != name {
			continue
		}
		if previous == "" {
			return errf("已经有一台叫 %s 的机器，请换个名称", name)
		}
		if strings.EqualFold(previous, m.Fingerprint) {
			return nil
		}
		break
	}
	if previous != "" {
		return errf("机器登记已变化，请刷新后重新核对")
	}
	return nil
}

var (
	pairHead     = regexp.MustCompile(`peer\s+add\s+(\S+)\s+(\S+)`)
	pairToken    = regexp.MustCompile(`--token[ =]+(\S+)`)
	pairFallback = regexp.MustCompile(`(?:^|\s)--fallback[ =]+(\S+)`)
	pairFP       = regexp.MustCompile(`(?i)--fingerprint[ =]+(sha256:[0-9a-f]{64})\b`)
)

// cleanCommand 去掉聊天软件转发时常带上的换行、引号和自动替换的破折号；过长的文字不处理。
func cleanCommand(text string) (string, bool) {
	if len(text) > 16<<10 {
		return "", false
	}
	return strings.NewReplacer("“", " ", "”", " ", `"`, " ", "'", " ", "`", " ", "—", "--", "\\\n", " ", "\r", " ").Replace(text), true
}

// parsePairing 从一段文字里找出 `agent-cli-x peer add …`。
func parsePairing(text string) (*Pairing, bool) {
	text, ok := cleanCommand(text)
	if !ok {
		return nil, false
	}
	head := pairHead.FindStringSubmatch(text)
	token := pairToken.FindStringSubmatch(text)
	if head == nil || token == nil || strings.HasPrefix(head[1], "-") || strings.HasPrefix(head[2], "-") {
		return nil, false
	}
	p := &Pairing{Name: head[1], Addr: head[2], Token: token[1]}
	if fp := pairFP.FindStringSubmatch(text); fp != nil {
		p.Fingerprint = strings.ToLower(fp[1])
	}
	if m := pairFallback.FindStringSubmatch(text); m != nil && p.Addr != "hub://" {
		ips := strings.Split(m[1], ",")
		if len(ips) > 3 || p.Fingerprint == "" {
			return nil, false
		}
		host := p.Addr
		if primary, err := netip.ParseAddrPort(p.Addr); err == nil {
			host = primary.Addr().String()
		}
		var others []string
		for _, ip := range ips {
			addr, err := netip.ParseAddr(ip)
			if err != nil || !addr.Is4() || addr.IsUnspecified() || addr.IsMulticast() || ip == "255.255.255.255" {
				return nil, false
			}
			if ip != host && !slices.Contains(others, ip) {
				others = append(others, ip)
			}
		}
		p.Fallback = strings.Join(others, ",")
	}
	return p, true
}
