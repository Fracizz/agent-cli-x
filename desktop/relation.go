package main

import (
	"context"
	"net"
	"path/filepath"
	"slices"
	"strings"
)

// 访问关系。能出现在机器列表里的，本机一定能访问它；区别在于它能不能反过来访问本机。
const (
	relationBoth    = "both"    // 双向
	relationOut     = "out"     // 仅本机可以访问它
	relationUnknown = "unknown" // 对方离线或版本较旧，还不能确认
)

// Reverse 是 CLI 给出的反向访问结果，旧版本对端没有。
type Reverse struct {
	Access bool   `json:"access"`
	Token  string `json:"token"`
	// Registered 且 Access 为 false：它登记过本机，但令牌已撤销或过期。
	Registered bool `json:"registered"`
}

type Relation struct {
	Machine string `json:"machine"`
	Kind    string `json:"kind"`
	// Token 是它访问本机所用的令牌名称。
	Token string `json:"token,omitempty"`
	// Stale 表示它登记过本机，但令牌已失效。
	Stale bool `json:"stale,omitempty"`
	// Guess 表示根据访问记录里的 IP 推断，没有得到对方确认。
	Guess bool `json:"guess,omitempty"`
}

// Visitor 能访问本机，但不在本机的机器列表里。
type Visitor struct {
	Token    string `json:"token"`
	IP       string `json:"ip,omitempty"`
	Hostname string `json:"hostname,omitempty"`
	Last     string `json:"last,omitempty"`
	Expires  string `json:"expires,omitempty"`
}

type RelationMap struct {
	Machines []Relation `json:"machines"`
	Incoming []Visitor  `json:"incoming"`
}

type restrictedProfile struct {
	Workspace      string `json:"workspace"`
	Preset         string `json:"preset"`
	Upload         bool   `json:"upload"`
	Download       bool   `json:"download"`
	ReadProjectEnv bool   `json:"read_project_env"`
	Sandbox        bool   `json:"sandbox"`
}

type tokenInfo struct {
	Restricted *restrictedProfile `json:"restricted,omitempty"`
	Name       string             `json:"name"`
	Created    string             `json:"created"`
	NoRelay    bool               `json:"no_relay"`
	IP         string             `json:"ip,omitempty"`
	Hostname   string             `json:"hostname,omitempty"`
	Expires    string             `json:"expires"`
	Expired    bool               `json:"expired"`
}

type visit struct{ token, ip, last, hostname string }

// visits 从审计日志汇总“令牌 + 来源 IP”的最近一次成功访问，忽略本机自己的请求。
func visits(list []Activity) []visit {
	var out []visit
	index := make(map[[2]string]int)
	for _, a := range list { // 新的在前
		ip := net.ParseIP(a.IP)
		// 中继的审计来源形如 hub:IP，可按令牌展示，不能用于推断直连关系。
		viaHub := strings.HasPrefix(a.IP, "hub:") && net.ParseIP(strings.TrimPrefix(a.IP, "hub:")) != nil
		if !a.OK || a.Caller == "" || (!viaHub && (ip == nil || ip.IsLoopback())) {
			continue
		}
		key := [2]string{a.Caller, a.IP}
		i, ok := index[key]
		if !ok {
			i = len(out)
			index[key] = i
			out = append(out, visit{token: a.Caller, ip: a.IP, last: a.TS})
		}
		if a.Op == "pair" && out[i].hostname == "" {
			out[i].hostname = a.Text
		}
	}
	return out
}

func attachVisits(tokens []tokenInfo, seen []visit) {
	latest := make(map[string]visit)
	for _, v := range seen {
		if _, ok := latest[v.token]; !ok {
			latest[v.token] = v
		}
	}
	for i := range tokens {
		t := &tokens[i]
		if v, ok := latest[t.Name]; ok && v.last >= t.Created {
			t.IP, t.Hostname = v.ip, v.hostname
		}
	}
}

func buildRelations(machines []Machine, tokens []tokenInfo, seen []visit) RelationMap {
	out := RelationMap{Machines: []Relation{}, Incoming: []Visitor{}}
	valid := map[string]tokenInfo{}
	for _, t := range tokens {
		if !t.Expired {
			valid[t.Name] = t
		}
	}
	seen = slices.DeleteFunc(slices.Clone(seen), func(v visit) bool {
		t, ok := valid[v.token]
		return !ok || v.last < t.Created
	})
	usedToken, usedIP := map[string]bool{}, map[string]bool{}
	for _, m := range machines {
		r := Relation{Machine: m.Name, Kind: relationUnknown}
		host, _, err := net.SplitHostPort(m.Addr)
		if err != nil {
			host = m.Addr
		}
		usedIP[host] = true
		if m.Reverse != nil {
			r.Kind, r.Token, r.Stale = relationOut, m.Reverse.Token, m.Reverse.Registered
			if _, ok := valid[r.Token]; m.Reverse.Access && ok {
				r.Kind = relationBoth
			} else if m.Reverse.Access {
				// 上次查询之后令牌已被撤销或过期，对方离线时也要如实显示
				r.Token, r.Stale = "", true
			}
		} else if i := slices.IndexFunc(seen, func(v visit) bool { return v.ip == host }); i >= 0 {
			r.Kind, r.Token, r.Guess = relationBoth, seen[i].token, true
		}
		if r.Kind == relationBoth && r.Token != defaultToken {
			usedToken[r.Token] = true
		}
		out.Machines = append(out.Machines, r)
	}
	// 默认令牌可能多台机器共用，按来源 IP 分别列出
	for _, v := range seen {
		if v.token == defaultToken && !usedIP[v.ip] {
			out.Incoming = append(out.Incoming, Visitor{Token: v.token, IP: v.ip, Last: v.last})
		}
	}
	for _, t := range tokens {
		if t.Name == defaultToken || t.Expired || usedToken[t.Name] {
			continue
		}
		v := Visitor{Token: t.Name, Expires: t.Expires}
		if i := slices.IndexFunc(seen, func(s visit) bool { return s.token == t.Name }); i >= 0 {
			v.IP, v.Last, v.Hostname = seen[i].ip, seen[i].last, seen[i].hostname
		}
		out.Incoming = append(out.Incoming, v)
	}
	slices.SortStableFunc(out.Incoming, func(a, b Visitor) int { return strings.Compare(b.Last, a.Last) })
	return out
}

const (
	defaultToken = "default"
	// relationHistory 是推断关系时回看的访问记录条数。
	relationHistory = 5000
)

// Relations 返回本机与其他机器之间的访问方向。
func (d *Desk) Relations(ctx context.Context) (RelationMap, error) {
	var tokens []tokenInfo
	if d.initialized() {
		if err := d.cli.query(ctx, &tokens, "token", "list"); err != nil {
			return RelationMap{}, err
		}
	}
	list, err := readAudit(filepath.Join(homeDir(), "audit"), relationHistory)
	if err != nil {
		return RelationMap{}, err
	}
	machines := d.monitor.Snapshot()
	if !d.initialized() {
		// 没有开放访问，任何机器都不能反向访问
		for i := range machines {
			machines[i].Reverse = &Reverse{}
		}
	}
	return buildRelations(machines, tokens, visits(list)), nil
}
