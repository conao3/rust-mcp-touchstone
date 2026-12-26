set -eu
read_line() { IFS= read -r line; case "$line" in *"$1"*) ;; *) exit 21 ;; esac; }
read_line initialize
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-03-26","serverInfo":{"name":"fixture","version":"1"},"capabilities":{"tools":{}}}}'
read_line notifications/initialized
read_line tools/list
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[],"nextCursor":"more"}}'
read_line more
if [ "$1" = bad ]; then
    echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"bad name","inputSchema":{"type":"array"}}]}}'
    read_line tools/call
    echo '{"jsonrpc":"2.0","id":4,"result":{"isError":"yes","content":[{"type":"text"}]}}'
else
    echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"good","description":"test","inputSchema":{"type":"object","additionalProperties":false}}]}}'
    read_line tools/call
    echo '{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"missing name"}}'
fi
if read -r line; then exit 22; fi
