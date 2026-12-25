package main

import (
	"regexp"
	"strings"
)

// Pairing 是配对命令里的内容。
type Pairing struct {
	Name        string `json:"name"`
	Addr        string `json:"addr"`
	Token       string `json:"token"`
	Fingerprint string `json:"fingerprint"`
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
	pairHead  = regexp.MustCompile(`peer\s+add\s+(\S+)\s+(\S+)`)
	pairToken = regexp.MustCompile(`--token[ =]+(\S+)`)
	pairFP    = regexp.MustCompile(`(?i)--fingerprint[ =]+(sha256:[0-9a-f]{64})\b`)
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
	return p, true
}
