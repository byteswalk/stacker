import { useCallback, useEffect, useState } from "react";
import { ConfirmModal, useToast } from "../../ui";
import {
  agentNote, checkBinding, checkTone, groupByRepo, listBindings, reapplyBinding, remoteLine, removeBinding, setBindingIdentity,
  type BindingView, type CheckReport,
} from "./api";

function platformLabel(platform: string) {
  if (platform === "github") return "GitHub";
  if (platform === "gitee") return "Gitee";
  return platform.replace(/^custom:/, "");
}

/** Accounts bound to repositories: each repository's remotes, with check, reapply and unbind. */
export function Bindings({ refreshKey, busy }: { refreshKey: number; busy: boolean }) {
  const toast = useToast();
  const [list, setList] = useState<BindingView[] | null>(null);
  const [reports, setReports] = useState<Record<string, CheckReport | "running">>({});
  const [working, setWorking] = useState(false);
  const [unbinding, setUnbinding] = useState<BindingView | null>(null);

  const load = useCallback(async () => {
    try { setList(await listBindings()); } catch (error) { toast("读取仓库绑定失败：" + error, "err"); setList([]); }
  }, [toast]);
  useEffect(() => { void load(); }, [load, refreshKey]);

  async function runAction(run: () => Promise<BindingView[]>, done: string) {
    setWorking(true);
    try { setList(await run()); setReports({}); toast(done, "ok"); }
    catch (error) { toast(String(error), "err"); }
    finally { setWorking(false); }
  }

  async function check(id: string) {
    setReports((r) => ({ ...r, [id]: "running" }));
    try { const report = await checkBinding(id); setReports((r) => ({ ...r, [id]: report })); }
    catch (error) { setReports((r) => ({ ...r, [id]: { status: "failed", message: String(error), remotes: [] } })); }
  }

  async function copyNote(repo: string) {
    try {
      const note = await agentNote(repo);
      await navigator.clipboard.writeText(note.text);
      toast(note.gh_hint ? `已复制。${note.gh_hint}` : "已复制，粘贴给智能体即可", note.gh_hint ? "info" : "ok");
    } catch (error) { toast("复制说明失败：" + error, "err"); }
  }

  const disabled = busy || working;
  const groups = groupByRepo(list ?? []);

  return <>
    <div className="grouphd" style={{ marginTop: 18 }}>
      <span className="gt"><i className="ti ti-link" /> 仓库绑定 <span className="cnt">{list === null ? "读取中…" : `${groups.length} 个仓库`}</span></span>
    </div>
    <div className="seclead">绑定写在仓库自己的 .git/config 里：在这个仓库里，任何终端和智能体推送都用绑定的账号，不需要 gh auth switch。</div>
    {list === null ? null : groups.length === 0 ? (
      <div className="empty"><div className="ei"><i className="ti ti-link" /></div><div className="eh">还没有绑定仓库</div><div className="ed">在上面的账号上点「绑定到仓库」，选择项目文件夹。</div></div>
    ) : groups.map((group) => (
      <div className="gitacc git-binding" key={group.repo}>
        <div className="gitacc-main">
          <span className="av st"><i className="ti ti-folder" /></span>
          <div className="mt">
            <div className="t"><span className="mono">{group.repo}</span></div>
            {group.items[0].exists && <div className="s dim">{group.items[0].remotes.map((remote) => <div key={remote.name}>{remoteLine(remote)}</div>)}</div>}
          </div>
          <div className="gitacc-acts">
            <button className="gh sm" disabled={disabled || !group.items.some((i) => i.exists)} onClick={() => copyNote(group.repo)}><i className="ti ti-copy" /> 复制说明给智能体</button>
          </div>
        </div>
        {group.items.map((item) => {
          const report = reports[item.id];
          return <div className="srcrow" key={item.id}>
            <div className="mt">
              <div className="t">
                {platformLabel(item.platform)} · {item.account}{" "}
                {!item.exists ? <span className="bd w">仓库已删除或移动</span>
                  : !item.applied ? <span className="bd w">配置被改动</span>
                  : <span className="bd g">已绑定</span>}
                {item.identity && <span className="bd b" title={`${item.identity.name} <${item.identity.email}>`}>提交身份</span>}
              </div>
              {report === "running" && <div className="s dim">检查中…</div>}
              {report && report !== "running" && <div className={`s binding-check ${checkTone(report.status)}`}>{report.message}</div>}
            </div>
            {item.exists && <button className="gh sm" disabled={disabled || report === "running"} onClick={() => check(item.id)}><i className="ti ti-stethoscope" /> 检查</button>}
            {item.exists && !item.applied && <button className="gh sm" disabled={disabled} onClick={() => runAction(() => reapplyBinding(item.id), "已重新应用")}><i className="ti ti-refresh" /> 重新应用</button>}
            {item.exists && !item.identity && <button className="gh sm" disabled={disabled} title="用这个账号的提交身份提交" onClick={() => runAction(() => setBindingIdentity(item.id), "已设为这个仓库的提交身份")}><i className="ti ti-id" /> 设为提交身份</button>}
            {item.exists
              ? <button className="gh sm danger" disabled={disabled} onClick={() => setUnbinding(item)}><i className="ti ti-unlink" /> 解绑</button>
              : <button className="gh sm" disabled={disabled} onClick={() => runAction(() => removeBinding(item.id), "已移除记录")}><i className="ti ti-trash" /> 移除记录</button>}
          </div>;
        })}
      </div>
    ))}
    {unbinding && <ConfirmModal title="解绑仓库" icon="ti-unlink" danger busy={working}
      message={<>将从 <b>{unbinding.repo}</b> 的 .git/config 里移除 {platformLabel(unbinding.platform)} · {unbinding.account} 的绑定。之后这个仓库推送时按这台机器的全局设置。</>}
      confirmLabel="确认解绑"
      onConfirm={async () => { const target = unbinding; setUnbinding(null); await runAction(() => removeBinding(target.id), "已解绑"); }}
      onClose={() => setUnbinding(null)} />}
  </>;
}
