# 合并冲突实战教程：hello.py

> 这是一次**刻意制造**的合并冲突，用来练习 Git 的合并与冲突处理。
> 仓库里已经准备好两条分支，它们修改了 `hello.py` 的同一行。

## 0. 已经准备好的现场

| 分支 | 最新提交 | `main()` 里的那一行 |
| --- | --- | --- |
| `main` | `main: 问候对象改为 Python，并添加合并冲突教程` | `print(greet("Python"))` |
| `feature/greeting` | `feature: 问候对象改为 GitHub` | `print(greet("GitHub"))` |

两条分支从同一个提交分叉，各自改了同一行：

```text
* main: 问候对象改为 Python，并添加合并冲突教程   ← 当前分支
| * feature: 问候对象改为 GitHub     ← feature/greeting
|/
* Add hello world program and README
```

因为改的是**同一行**，Git 无法替你决定保留哪一边，合并时就会报冲突。这正是我们要练习的场景。

---

## 1. 合并前先确认起点

在项目目录打开 PowerShell：

```powershell
cd E:\Projects\HelloWorld
git status
git log --oneline --graph --all
```

预期 `git status` 显示：

```text
On branch main
Your branch is up to date with 'origin/main'.

nothing to commit, working tree clean
```

如果工作区不干净，先提交或撤销改动再继续。

---

## 2. 执行合并（冲突在这里发生）

```powershell
git merge feature/greeting
```

会看到：

```text
Auto-merging hello.py
CONFLICT (content): Merge conflict in hello.py
Automatic merge failed; fix conflicts and then commit the result.
```

逐句解释：

- `Auto-merging hello.py`：Git 正在尝试自动合并 `hello.py`
- `CONFLICT (content)`：同一处内容被两边改成了不同结果
- `Automatic merge failed`：自动合并失败，需要你人工决定
- `fix conflicts and then commit the result`：解决后提交

**注意**：此时合并没有完成，仓库处于「合并中」的中间状态。

---

## 3. 查看冲突状态

```powershell
git status
```

输出里会多出一段：

```text
You have unmerged paths.
  (fix conflicts and run "git commit")
  (use "git merge --abort" to abort the merge)

Unmerged paths:
  (use "git add <file>..." to mark resolution)
	both modified:   hello.py
```

- `You have unmerged paths`：有文件还没解决冲突
- `both modified`：这个文件两边都改过
- 想放弃这次合并，随时可以 `git merge --abort`（见第 10 步）

也可以只看冲突文件：

```powershell
git diff --name-only --diff-filter=U
```

---

## 4. 打开 hello.py，看懂冲突标记

用编辑器打开 `hello.py`，会看到这样的结构：

```python
def main() -> None:
<<<<<<< HEAD
    print(greet("Python"))
=======
    print(greet("GitHub"))
>>>>>>> feature/greeting


if __name__ == "__main__":
    main()
```

三行标记的含义：

| 标记 | 含义 |
| --- | --- |
| `<<<<<<< HEAD` | 下面是**当前分支**（main）的内容 |
| `=======` | 两边的分隔线 |
| `>>>>>>> feature/greeting` | 下面是**要合进来的分支**（feature/greeting）的内容 |

Git 并没有搞坏文件，它只是把两种版本都摆出来，等你选择。

---

## 5. 决定保留什么，并删掉标记

有三种常见选择，挑一种改就行。

### 方案 A：保留 main 的版本

```python
def main() -> None:
    print(greet("Python"))
```

### 方案 B：保留 feature 的版本

```python
def main() -> None:
    print(greet("GitHub"))
```

### 方案 C：两个都要

```python
def main() -> None:
    print(greet("Python"))
    print(greet("GitHub"))
```

**关键规则**：不管你选哪种，`<<<<<<<`、`=======`、`>>>>>>>` 这三行必须全部删除，一个字符都不能留。

> 如果只有一边的内容有用，就把另一边连同标记整段删掉，只留最终想要的代码。

**推荐第一次练习用方案 C**：既保留了双方改动，又能直观看到「人工合并」的价值。

---

## 6. 验证程序能跑

```powershell
python hello.py
```

- 方案 A 输出 `Hello, Python!`
- 方案 B 输出 `Hello, GitHub!`
- 方案 C 输出两行：
  ```text
  Hello, Python!
  Hello, GitHub!
  ```

跑不通说明改坏了，先修好再继续。

---

## 7. 告诉 Git：冲突已解决

```powershell
git add hello.py
```

`git add` 在这里的作用不是「暂存新文件」，而是**标记这个文件的冲突已经处理完毕**。

再看一眼状态：

```powershell
git status
```

应该显示：

```text
All conflicts fixed but you are still merging.
  (use "git commit" to conclude merge)
```

---

## 8. 提交，完成这次合并

```powershell
git commit -m "Merge branch 'feature/greeting' into main"
```

> 如果不加 `-m`，Git 会打开默认编辑器让你确认合并信息，新手容易卡在 Vim 里，所以这里直接给信息更稳。

完成后 `git status` 会回到干净状态：

```text
On branch main
Your branch is ahead of 'origin/main' by 1 commit.
nothing to commit, working tree clean
```

---

## 9. 确认合并结果

```powershell
git log --oneline --graph --decorate
```

会看到两条线并成一条：

```text
*   Merge branch 'feature/greeting' into main
|\
| * feature: 问候对象改为 GitHub
* | main: 问候对象改为 Python
|/
* Add hello world program and README
```

`hello.py` 里现在是你在第 5 步选定的版本，两条分支的改动都被保留在历史里。

最后推送到 GitHub：

```powershell
git push
```

刷新 https://github.com/mermaid-lanlan/HelloGithub- 就能看到合并后的 `hello.py` 和这条合并记录。

---

## 10. 反悔了怎么办

**还没提交合并**（仍卡在第 3～7 步）：

```powershell
git merge --abort
```

工作区会恢复到合并前的样子，什么都不会丢。

**已经提交了这次合并**，想撤销这个合并提交：

```powershell
git reset --hard HEAD^
```

⚠️ 这会丢弃最后一次合并提交；如果已经 push 过，不要直接强推 `main`，更安全的做法是 `git revert -m 1 <合并提交的哈希>` 再推送。

---

## 11. 在 GitHub 网页上解决冲突（Pull Request 场景）

真实协作中更常见的是通过 Pull Request 合并：

1. 打开 https://github.com/mermaid-lanlan/HelloGithub-/pull/new/feature/greeting
2. 创建 PR 后，页面会提示 *This branch has conflicts that must be resolved*
3. 点 **Resolve conflicts**，在网页编辑器里删掉冲突标记、改好内容
4. 点 **Mark as resolved**，再点 **Commit merge**

网页解决后，本机记得先同步：

```powershell
git switch main
git pull
```

---

## 12. 为什么会冲突，怎么少踩坑

- 冲突的本质：**两条分支改了同一个文件的同一区域**，Git 不敢替你做决定。
- 冲突不是报错，也不是你操作失误，它是 Git 把决定权交给你。
- 减少冲突的习惯：
  - 分支开得短，改完尽快合并
  - 每天先 `git pull` 再开工
  - 一个分支只做一件事
  - 大改之前先和协作者打个招呼

---

## 速查表

```powershell
git merge <分支名>              # 开始合并
git status                      # 看哪些文件冲突
git diff                        # 看冲突内容
# 编辑文件，删除 <<<<<<< ======= >>>>>>> 并改成想要的结果
git add <文件>                  # 标记冲突已解决
git commit -m "Merge ..."       # 完成合并
git push                        # 推到 GitHub
git merge --abort               # 放弃这次合并
```
