// 协议帧与 JSON 语法复用标准库；遍历只增加重复键、深度和值数限制。
package component

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"unicode/utf8"
)

const (
	maxBytes    = 16 * 1024 * 1024
	maxDepth    = 64
	maxElements = 65536
)

func exact(message map[string]any, names ...string) bool {
	if len(message) != len(names) {
		return false
	}
	for _, name := range names {
		if _, ok := message[name]; !ok {
			return false
		}
	}
	return true
}

func requestID(value any) int64 {
	number, ok := value.(json.Number)
	if !ok {
		return -1
	}
	id, err := number.Int64()
	if err != nil || id < 0 {
		return -1
	}
	return id
}

func readFrame(input io.Reader) (map[string]any, error) {
	var header [4]byte
	if _, err := io.ReadFull(input, header[:]); err != nil {
		return nil, errors.New("incomplete component frame")
	}
	size := binary.BigEndian.Uint32(header[:])
	if size == 0 || size > maxBytes {
		return nil, errors.New("component frame exceeds byte limit")
	}
	body := make([]byte, size)
	if _, err := io.ReadFull(input, body); err != nil {
		return nil, errors.New("incomplete component frame")
	}
	return parseJSON(body)
}

func writeFrame(output io.Writer, message map[string]any) error {
	body, err := json.Marshal(message)
	if err != nil {
		return fmt.Errorf("invalid handler response: %w", err)
	}
	if len(body) == 0 || len(body) > maxBytes {
		return errors.New("component frame exceeds byte limit")
	}
	if _, err := parseJSON(body); err != nil {
		return err
	}
	var header [4]byte
	binary.BigEndian.PutUint32(header[:], uint32(len(body)))
	if err := writeAll(output, header[:]); err != nil {
		return err
	}
	return writeAll(output, body)
}

func writeAll(output io.Writer, data []byte) error {
	_, err := io.Copy(output, bytes.NewReader(data))
	return err
}

func parseJSON(body []byte) (map[string]any, error) {
	if !utf8.Valid(body) {
		return nil, errors.New("component frame is not UTF-8")
	}
	decoder := json.NewDecoder(bytes.NewReader(body))
	decoder.UseNumber()
	remaining := maxElements
	value, err := parseValue(decoder, 0, &remaining)
	if err != nil {
		return nil, err
	}
	if _, err := decoder.Token(); err != io.EOF {
		return nil, errors.New("invalid component JSON")
	}
	object, ok := value.(map[string]any)
	if !ok {
		return nil, errors.New("component message must be an object")
	}
	return object, nil
}

func parseValue(decoder *json.Decoder, depth int, remaining *int) (any, error) {
	if depth > maxDepth || *remaining <= 0 {
		return nil, errors.New("wire JSON exceeds limit")
	}
	*remaining--
	token, err := decoder.Token()
	if err != nil {
		return nil, errors.New("invalid component JSON")
	}
	delim, ok := token.(json.Delim)
	if !ok {
		return token, nil
	}
	if depth == maxDepth {
		return nil, errors.New("wire JSON exceeds depth limit")
	}
	switch delim {
	case '{':
		object := make(map[string]any)
		for decoder.More() {
			key, err := decoder.Token()
			if err != nil {
				return nil, errors.New("invalid component JSON")
			}
			name, ok := key.(string)
			if !ok {
				return nil, errors.New("invalid component JSON")
			}
			if _, exists := object[name]; exists {
				return nil, errors.New("duplicate JSON field")
			}
			value, err := parseValue(decoder, depth+1, remaining)
			if err != nil {
				return nil, err
			}
			object[name] = value
		}
		if end, err := decoder.Token(); err != nil || end != json.Delim('}') {
			return nil, errors.New("invalid component JSON")
		}
		return object, nil
	case '[':
		array := make([]any, 0)
		for decoder.More() {
			value, err := parseValue(decoder, depth+1, remaining)
			if err != nil {
				return nil, err
			}
			array = append(array, value)
		}
		if end, err := decoder.Token(); err != nil || end != json.Delim(']') {
			return nil, errors.New("invalid component JSON")
		}
		return array, nil
	default:
		return nil, errors.New("invalid component JSON")
	}
}
