import os
from pathlib import Path
import sys


def main():
    pid_path, log_path, working_directory, *command = sys.argv[1:]
    reader, writer = os.pipe()
    first_child = os.fork()
    if first_child:
        os.close(writer)
        with os.fdopen(reader) as status:
            error = status.read()
        os.waitpid(first_child, 0)
        if error:
            raise SystemExit(error)
        return

    os.close(reader)
    try:
        os.setsid()
        if os.fork():
            os._exit(0)
        os.chdir(working_directory)
        os.umask(0o077)
        with open(os.devnull, "rb") as input_file, open(log_path, "ab", buffering=0) as log_file:
            os.dup2(input_file.fileno(), 0)
            os.dup2(log_file.fileno(), 1)
            os.dup2(log_file.fileno(), 2)
        server_python_home = os.environ.pop("SAIL_SERVER_PYTHONHOME", "")
        if server_python_home:
            os.environ["PYTHONHOME"] = server_python_home
        server_python_path = os.environ.pop("SAIL_SERVER_PYTHONPATH", "")
        if server_python_path:
            os.environ["PYTHONPATH"] = server_python_path
        temporary_pid = Path(f"{pid_path}.{os.getpid()}.tmp")
        temporary_pid.write_text(f"{os.getpid()}\n")
        temporary_pid.replace(pid_path)
        os.execv(command[0], command)
    except BaseException as error:
        message = f"Sail 后台启动失败：{error}\n".encode()
        os.write(writer, message)
        os.write(2, message)
        os._exit(1)


if __name__ == "__main__":
    main()
