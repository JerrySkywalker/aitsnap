# Word reports / Word 报告

## 使用

1. 在 Word 报告区选择原图和场景快照，调整顺序、说明和标题。单列及两列表格均将图片嵌入文档。启用每日目标后，原生对话框提示按本机日期命名，并记住当天首次选择的目标。前一份报告完成后，同一天由原生对话框再次确认向原目标追加。排队的报告可以取消，已提交或取消的记录可以归档。
2. 选择创建或追加，并选择对应的本机 `.docx`。排队后选择“执行报告”，重新选择同一目标并确认。创建会拒绝覆盖，在其他编辑器中打开的目标和正在运行的同会话 Word 会使任务排队等待。
3. 工作进程先在隔离目录生成并核对候选文件。发布前的异常保留排队状态，可以重试。记录发布意图后发生中断时，任务转为待核对。用“只读核对”选择同一文档。已保存标记与持久化输出 SHA-256 同时匹配时，报告转为已提交。
4. 如果中断后目标名空缺，选择“核验并恢复原件”，在本机对话框重选原目标路径。应用核对备份身份和原始 SHA-256，只向空缺的目标名恢复原件。原件已经在原处时也可核验并结案。若另一文件已在该位置，会拒绝操作。恢复后需要重新排队。
5. 创建报告时，若另一文件先占用了目标名，Windows 确认拒绝无覆盖重命名后会显示“目标冲突，未写入”。中断后可重选相同路径并只读核验保存结果。即使原候选仍在，单凭当前文件状态也无法确定先前是否发布。此时应用保留待核对记录、候选和目标名上的其他文件，供人工核验。旧记录缺少原件身份且没有可核验输出时需人工处理。日报在排队和执行时都会核对前一份已提交的文档。 日报创建确认“目标冲突，未写入”后，如果当天没有其他记录仍绑定目标，可以在原生对话框中选择新的 DOCX 并排队。执行新任务时，重新选择同一 DOCX 并确认。

追加先锁定原文件、核对磁盘身份，并让 Word 修改工作副本。已验证的工作副本从同一目录提交，原文档更名为 `.aitsnap-original-<job-id>.docx` 留作恢复。报告记录显示该文件名。若提交冲突，应用不会覆盖新出现的文档；恢复副本仍保留，需检查目录中的实际文件。具有额外链接、受保护、加密，或继承权限会变化的文件会拒绝追加。

预览含明确自动报告模式的旧设置后，可将文件名建议带到报告草稿。创建单独文档时，选择“按旧版文件名建议选择新 DOCX”。应用按本机当前时间建议旧版格式的名称，保存位置由您在系统对话框中选择。报告排队后，执行时仍需重新选择同一目标并确认。

如果报告只有一张从旧批次导入且通过校验的原图，可在每日目标下明确选择“使用归档原图的旧批次日期”。原生文件对话框显示换算后的 Windows 本机日期。校验失败时应用拒绝排队。日期只影响建议文件名和每日目标，仍须自行选择 `.docx` 并在执行前重新确认。

## Use

1. Add captured originals and rendered scene snapshots in the reporting pane. Adjust order, captions and heading, then choose a single column or a two-column table. Pictures are embedded. The daily option suggests a name using the local date and remembers the first confirmed destination for that date. Both queueing and execution compare the recorded predecessor SHA-256 to the latest committed daily document. A previously restored or edited copy fails this check. Queued reports can be cancelled. Committed, cancelled, restored and confirmed no-write records can be archived.
2. Choose a local DOCX for creation or append. To run a queued job, select the same target in the native dialog and confirm. Creation refuses overwrite. Locked documents and existing Word processes in the interactive session leave a report queued.
3. The worker verifies a candidate and the host flushes it in the destination directory before recording publication intent. An interruption before intent leaves the report queued. An interruption after intent marks it uncertain. Select the same document through read-only inspection. A saved marker and the previously recorded output SHA-256 must both match before the report is marked committed.
4. If an interrupted append leaves the selected name vacant, use the recovery action and select that same path again. The host checks the original file identity and SHA-256 before restoring its backup. It can also settle a report when the exact original is already back. A competing document keeps the report uncertain. Queue a new report after restoration.
5. If a different file wins the destination name during creation, a definite Windows no-replace collision records a terminal no-write result. If the process ends before recording it, select the same path for read-only verification of a saved result. The presence of the original candidate can coexist with an earlier publication. Ambiguous cases stay uncertain and retain the candidate and the competing file for review. A historical report without original identity or a verifiable saved result stays uncertain for manual review. After a confirmed no-write collision when creating a daily report, you can choose and queue a new DOCX in the native dialog if no other record still binds a target for that date. To run the new job, select that same DOCX again and confirm.

An append gives Word a private working copy. The host checks the selected file’s identity and keeps its open handle exclusive. It preserves the full original under `.aitsnap-original-<job-id>.docx` before publishing the verified result without overwriting another arrival. Interrupted publication can leave this recoverable original next to the target. Files with incompatible access, restrictive attributes or multiple links are rejected. The append sequence uses two individually checked renames and may leave the target name briefly vacant.

After previewing archived settings with explicit automatic report mode, bring the filename suggestion into the draft. For a standalone report, choose the legacy filename suggestion action. It suggests a name in the legacy format using the current local time on the computer. Choose the location in the native dialog, then select that same target again and confirm when running the queued report.

For a daily report containing one verified original from an archived batch, you can explicitly choose the archived batch date. The native file dialog shows the date in the active Windows time zone. Verification failure prevents queueing. This changes the suggested basename and daily target date. Choose the DOCX yourself and confirm the same target before execution.

## Worker and local data

The packaged executable starts a separate interactive-user COM STA worker. It obtains Word from machine registration and verifies the local Microsoft-signed image. The worker starts Word suspended in the same private Job Object and on a separate non-switched desktop. It binds the native Word object model to the new process's own document window and the staged bootstrap file. A normal return requires closure of that private Word process. When the host loses the Job or reaches its deadline, termination reaches the helper and the Word process it owns. [Windows Job Objects](https://learn.microsoft.com/windows/win32/procthread/job-objects) · [Office native object model](https://learn.microsoft.com/windows/win32/api/oleacc/nf-oleacc-accessibleobjectfromwindow)

The request binds the input image digests and the source document SHA-256. The worker keeps the same read-only input handle across validation and Word open. Word supplies its live document's full Flat OPC model after inserting the markers and images. The worker forms a bounded DOCX package from that model and computes its SHA-256 before opening any output path. It preserves the XML namespace bindings inherited from the Word model. Original part types, binary bytes, and relationship IDs, types and targets must all match the retained entries. The worker keeps the exact output locked through Word's read-only reopen and marker and image-count verification. Unsupported or incomplete model exports leave the selected DOCX untouched. Real Word startup, model fidelity, layout and readback require an approved Word host. [Document.WordOpenXML](https://learn.microsoft.com/office/vba/api/word.document.wordopenxml) · [Flat OPC conversion](https://learn.microsoft.com/dotnet/api/documentformat.openxml.packaging.wordprocessingdocument.fromflatopcdocument)

The DOCX subset accepts ordinary unsigned, unencrypted, macro-free local documents. External relationships, embedded active objects, unsafe document fields, nonlocal paths, redirected components and other unsupported packages are rejected. Windows alternate data streams, including the Mark of the Web, are preserved on the original by refusing to copy a document that has them. Word's automation macro flag is set to ForceDisable during opening and restored on normal cleanup. Any Office profile startup behavior remains subject to the installed Office and its policy. [Microsoft Word AutomationSecurity](https://learn.microsoft.com/office/vba/api/word.application.automationsecurity)

The workspace journal retains the report description, source identities, queued scene snapshots, state and verified output digest. Temporary copies for the active report are kept in a directory with explicit access for the running user and Windows SYSTEM. Normal cleanup removes the files created by the worker and then the directory if empty. Interruption or unrecognized Office recovery files can leave a protected staging folder in the report journal. The folder contains only temporary working files. The workspace journal authorizes execution and recovery. A Word session already present before startup makes the report retryable. Ownership checks and termination apply to the newly created process handle.

For verified Qt captures, enable the archived batch date with one imported original, then choose the legacy automatic daily route. In the native file picker, select the original batch manifest again. The app validates its saved digest and the image under the selected capture layout. It routes by the local capture date and the exact local capture directory identity. A matched archived v1 entry supplies only a filename inside that directory. This works with Unicode directory names. Unverified Unicode index keys remain archival metadata. When there is no recorded destination, the app proposes the first free legacy filename using the capture time and numbered suffixes. The native dialog shows the exact path and create or append mode. Approval only queues the job. Changes to the original, destination, or approved mode require a new review. Word execution still requires separately choosing and confirming the same file.

旧版自动日报需要单张已核验的归档原图。勾选旧批次日期，选择“核对截图根目录并使用旧版自动日报”，再在原生对话框中选取导入时的旧批次清单。应用核验清单和原文件，使用本地截图日期及已选截图根目录的真实身份。v1 索引只提供同一目录内的文件名。该流程支持 Unicode 目录，旧 Unicode 哈希键仍作为归档元数据。当天没有绑定目标时，按截图时间和数字后缀建议首个未占用的文件名。请在原生对话框中确认完整路径和创建或追加方式。确认只加入队列，执行时仍要再次选择并确认同一文件。

Scoped jobs add a directory binding to the Modern queue journal. A preview version that predates this binding may refuse the new records. Keep a separate workspace copy before returning to an older preview. The legacy files and the imported index are left unchanged.

### 日报建议随已保存截图启动

在“热键和托盘”中勾选“保存原图后建议加入工作区日报”，再保存设置。单区及多区采集成功后，Modern 以当前工作区作为可信截图根，按截图当时的 Windows 本地日期建议每日 DOCX。首次目标使用截图时间和最小未占用编号。同一天若已有未结报告，需先处理该报告，已保存的截图仍可用于手动报告。复制而未保存的截图、没有完整留存的多区采集不会自动入队。

确认时可核对完整路径、原图数量和创建或追加。取消不会入队，候选路径或内容在确认期间变化时需重新核对。Word 仍通过原有队列入口预检，执行时另行选择并确认同一目标。

Under **Hotkeys and tray**, save the option to offer a workspace daily report after saving originals. The open workspace is the capture root. Modern calculates the local day from the capture time and suggests the first unused legacy-style name for that day, or the existing route after earlier jobs settle. It offers one confirmation for the complete set of saved originals. Copy-only and incomplete batches do not queue. The confirmation shows the exact path and create or append mode. Report execution remains a separate step with its own selection and confirmation.
