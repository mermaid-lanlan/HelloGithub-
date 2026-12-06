# HelloGithub-

美人鱼兰兰的第一个 GitHub 仓库，里面是一个最简单的 Python Hello World 程序。

## 程序说明

`hello.py` 定义了一个 `greet()` 函数，用来生成问候语；直接运行脚本时会打印：

```text
Hello, World!
```

## 运行方法

需要先安装 Python 3（安装时勾选 “Add Python to PATH”）。

在项目目录下打开终端，执行：

```bash
python hello.py
```

如果系统里同时有多个 Python 版本，也可以使用：

```bash
py hello.py
```

## 目录结构

```text
HelloGithub-/
├── hello.py     # Hello World 主程序
├── README.md    # 项目说明（本文件）
└── .gitignore   # Git 忽略规则
```

## 修改问候对象

`greet()` 支持传入名字，例如打印 `Hello, GitHub!`：

```python
from hello import greet

print(greet("GitHub"))
```

## 提交代码（新手向）

```bash
git add .
git commit -m "Add hello world program and README"
git push
```

首次推送前，需要先完成本机的 Git 用户信息和 SSH 密钥配置，详见仓库所有者本机的 Git/SSH 配置说明。
