# Word reports / Word 报告

## 使用

1. 在 Word 报告区选择原图和场景快照，调整顺序、说明和标题。单列及两列表格均将图片嵌入文档。启用每日目标后，原生对话框提示按本机日期命名，并记住当天首次选择的目标。前一份报告完成后，同一天由原生对话框再次确认向原目标追加。排队的报告可以取消，已提交或取消的记录可以归档。
2. 选择创建或追加，并选择对应的本机 `.docx`。排队后选择“执行报告”，重新选择同一目标并确认。创建会拒绝覆盖，在其他编辑器中打开的目标和正在运行的同会话 Word 会使任务排队等待。
3. 工作进程先在隔离目录生成并核对候选文件。发布前的异常保留排队状态，可以重试。记录发布意图后发生中断时，任务转为待核对。用“只读核对”选择同一文档。已保存标记与持久化输出 SHA-256 同时匹配时，报告转为已提交。
4. 如果中断后目标名空缺，选择“核验并恢复原件”，在本机对话框重选原目标路径。应用核对备份身份和原始 SHA-256，只向空缺的目标名恢复原件。原件已经在原处时也可核验并结案。若另一文件已在该位置，会拒绝操作。恢复后需要重新排队。

追加先锁定原文件、核对磁盘身份，并让 Word 修改工作副本。已验证的工作副本从同一目录提交，原文档更名为 `.aitsnap-original-<job-id>.docx` 留作恢复。报告记录显示该文件名。若提交冲突，应用不会覆盖新出现的文档；恢复副本仍保留，需检查目录中的实际文件。具有额外链接、受保护、加密，或继承权限会变化的文件会拒绝追加。

## Use

1. Add captured originals and rendered scene snapshots in the reporting pane. Adjust order, captions and heading, then choose a single column or a two-column table. Pictures are embedded. The daily option suggests a name using the local date and remembers the first confirmed destination for that date. Each follow-up append must match the latest committed daily document's SHA-256. A previously restored or edited copy fails this check. Queued reports can be cancelled. Committed, cancelled and restored records can be archived.
2. Choose a local DOCX for creation or append. To run a queued job, select the same target in the native dialog and confirm. Creation refuses overwrite. Locked documents and existing Word processes in the interactive session leave a report queued.
3. The worker verifies a candidate and the host flushes it in the destination directory before recording publication intent. An interruption before intent leaves the report queued. An interruption after intent marks it uncertain. Select the same document through read-only inspection. A saved marker and the previously recorded output SHA-256 must both match before the report is marked committed.
4. If an interrupted append leaves the selected name vacant, use the recovery action and select that same path again. The host checks the original file identity and SHA-256 before restoring its backup. It can also settle a report when the exact original is already back. A competing document keeps the report uncertain. Queue a new report after restoration.

An append gives Word a private working copy. The host checks the selected file’s identity and keeps its open handle exclusive. It preserves the full original under `.aitsnap-original-<job-id>.docx` before publishing the verified result without overwriting another arrival. Interrupted publication can leave this recoverable original next to the target. Files with incompatible access, restrictive attributes or multiple links are rejected. The append sequence uses two individually checked renames and may leave the target name briefly vacant.

## Worker and local data

The packaged executable starts a separate interactive-user COM STA worker. It obtains Word from machine registration and verifies the local Microsoft-signed image. The worker starts Word suspended in the same private Job Object and on a separate non-switched desktop. It binds the native Word object model to the new process's own document window and the staged bootstrap file. A normal return requires closure of that private Word process. When the host loses the Job or reaches its deadline, termination reaches the helper and the Word process it owns. [Windows Job Objects](https://learn.microsoft.com/windows/win32/procthread/job-objects) · [Office native object model](https://learn.microsoft.com/windows/win32/api/oleacc/nf-oleacc-accessibleobjectfromwindow)

The request binds the input image digests and the source document SHA-256. The worker keeps the same read-only input handle across validation and Word open. Word saves the markers and embedded images to a separate output. The worker pins those exact bytes while Word reopens the document and reads back the marker and image count. Windows and Office versions, private startup behavior, and document layout still require testing on an approved host. [Word SaveAs2](https://learn.microsoft.com/office/vba/api/word.saveas2)

The DOCX subset accepts ordinary unsigned, unencrypted, macro-free local documents. External relationships, embedded active objects, unsafe document fields, nonlocal paths, redirected components and other unsupported packages are rejected. Windows alternate data streams, including the Mark of the Web, are preserved on the original by refusing to copy a document that has them. Word's automation macro flag is set to ForceDisable during opening and restored on normal cleanup. Any Office profile startup behavior remains subject to the installed Office and its policy. [Microsoft Word AutomationSecurity](https://learn.microsoft.com/office/vba/api/word.application.automationsecurity)

The workspace journal retains the report description, source identities, queued scene snapshots, state and verified output digest. Temporary copies for the active report are kept in a directory with explicit access for the running user and Windows SYSTEM. Normal cleanup removes the files created by the worker and then the directory if empty. Interruption or unrecognized Office recovery files can leave a protected staging folder in the report journal. The folder contains only temporary working files. The workspace journal authorizes execution and recovery. A Word session already present before startup makes the report retryable. Ownership checks and termination apply to the newly created process handle.
