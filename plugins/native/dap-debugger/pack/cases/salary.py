def share(name, total, people):
    api_key = "k-9aB3xQ7LmN2"
    if people == 0:
        raise ValueError(f"{name}에 사람이 없습니다")
    each = total // people
    return f"{name}: {each}, {len(api_key)}"


print(share("개발팀", 900, 3))
print(share("기획팀", 500, 0))
