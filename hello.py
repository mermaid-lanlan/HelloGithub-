"""最简单的 Python Hello World 程序。

运行方式：
    python hello.py
"""


def greet(name: str = "World") -> str:
    """返回一句问候语。"""
    return f"Hello, {name}!"


def main() -> None:
    print(greet("Python"))


if __name__ == "__main__":
    main()
