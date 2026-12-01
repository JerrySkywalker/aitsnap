# Word reports / Word 报告

## 使用

1. 在 Word 报告区选择原图和场景快照，调整顺序、说明和标题。单列及两列表格均将图片嵌入文档。启用每日目标后，原生对话框提示按本机日期命名，并记住当天首次选择的目标。前一份报告完成后，同一天由原生对话框再次确认向原目标追加。排队的报告可以取消，已提交或取消的记录可以归档。
2. 选择创建或追加，并选择对应的本机 `.docx`。排队后选择“执行报告”，重新选择同一目标并确认。创建会拒绝覆盖，在其他编辑器中打开的目标和正在运行的同会话 Word 会使任务排队等待。
3. 一次处理中断后，状态会转为待核对。用“只读核对”再次选择相同文档。只有持久化的输出 SHA-256 和 Word 重开读出的已保存标记同时匹配，状态才会转为已提交。核对不会重新插入图片。

追加先锁定原文件、核对磁盘身份，并让 Word 修改工作副本。已验证的工作副本从同一目录提交，原文档更名为 `.aitsnap-original-<job-id>.docx` 留作恢复。报告记录显示该文件名。若提交冲突，应用不会覆盖新出现的文档；恢复副本仍保留，需检查目录中的实际文件。具有额外链接、受保护、加密，或继承权限会变化的文件会拒绝追加。

## Use

1. Add captured originals and rendered scene snapshots in the reporting pane. Adjust order, captions and heading, then choose a single column or a two-column table. Pictures are embedded. The daily option suggests a name using the local date and remembers the first confirmed destination for that date. Once a daily report settles, select the same document to append another report. You can cancel queued reports and archive committed or cancelled records.
2. Choose a local DOCX for creation or append. To run a queued job, select the same target in the native dialog and confirm. Creation refuses overwrite. Locked documents and existing Word processes in the interactive session leave a report queued.
3. An interrupted operation enters the uncertain state. Select the same document through read-only inspection. A saved marker and the previously recorded output SHA-256 must both match before the report is marked committed. Inspection never replays insertion.

An append gives Word a private working copy. The host checks the selected file’s identity and keeps its open handle exclusive. It preserves the full original under `.aitsnap-original-<job-id>.docx` before publishing the verified result without overwriting another arrival. Interrupted publication can leave this recoverable original next to the target. Files with incompatible access, restrictive attributes or multiple links are rejected. The append sequence uses two individually checked renames and may leave the target name briefly vacant.

## Worker and local data

The app’s own packaged executable runs once per request as a separate Windows user process. It starts COM in STA mode and uses the installed Word application. The child receives only staged copies, plus a bounded, correlated request. It embeds each image, saves a job-specific marker and reopens the result to read the marker back. The hosted child runs in a one-process Job Object. Timeouts terminate that helper, and normal completion closes documents and quits the private Word instance. Office lifecycle and document layout require validation on an approved Word installation.

The DOCX subset accepts ordinary unsigned, unencrypted, macro-free local documents. External relationships, embedded active objects, unsafe document fields, nonlocal paths, redirected components and other unsupported packages are rejected. Windows alternate data streams, including the Mark of the Web, are preserved on the original by refusing to copy a document that has them. Word's automation macro flag is set to ForceDisable during opening and restored on normal cleanup. Any Office profile startup behavior remains subject to the installed Office and its policy. [Microsoft Word AutomationSecurity](https://learn.microsoft.com/office/vba/api/word.application.automationsecurity)

The workspace journal retains the report description, source identities, queued scene snapshots, state and verified output digest. Temporary copies for the active report are kept in a directory with explicit access for the running user and Windows SYSTEM. Normal cleanup removes the files created by the worker and then the directory if empty. Interruption or unrecognized Office recovery files can leave a protected staging folder in the report journal. The folder contains only temporary working files. The workspace journal authorizes execution and recovery. Existing Office installations are never attached through the running-object table, and the host does not terminate independent Word processes.
