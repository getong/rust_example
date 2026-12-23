local previous_offset = redis.call('GET', KEYS[1])
if previous_offset and previous_offset >= ARGV[1] then
  return 0
end

if ARGV[2] == 'upsert' then
  redis.call('SET', KEYS[2], ARGV[3])
elseif ARGV[2] == 'delete' then
  redis.call('DEL', KEYS[2])
end
redis.call('SET', KEYS[1], ARGV[1])
return 1
