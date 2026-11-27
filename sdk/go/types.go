// 字段合同来自编译器；边界转换后直接交付具体 Go 值，不复制整份记录。
package component

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"regexp"
	"slices"
	"time"
)

var (
	decimalPattern  = regexp.MustCompile(`^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$`)
	uuidPattern     = regexp.MustCompile(`(?i)^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$`)
	timePattern     = regexp.MustCompile(`^[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{3})?$`)
	datetimePattern = regexp.MustCompile(`^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,3})?(?:Z|[+-][0-9]{2}:[0-9]{2})$`)
)

type TypeSchema struct {
	Type    string                `json:"type"`
	Minimum string                `json:"minimum,omitempty"`
	Maximum string                `json:"maximum,omitempty"`
	Value   *TypeSchema           `json:"value,omitempty"`
	Fields  map[string]TypeSchema `json:"fields,omitempty"`
	Values  []string              `json:"values,omitempty"`
}

type Manifest struct {
	Port         string                `json:"port"`
	Schema       string                `json:"schema"`
	Adapter      string                `json:"adapter"`
	Operations   []string              `json:"operations"`
	Capabilities []string              `json:"capabilities"`
	Setting      *TypeSchema           `json:"setting"`
	Inputs       map[string]TypeSchema `json:"inputs"`
	Outputs      map[string]TypeSchema `json:"outputs"`
	Errors       map[string]TypeSchema `json:"errors"`
}

func decodeTyped(value any, schema TypeSchema) (any, error) {
	result, err := decodeValue(value, schema)
	if err != nil || result == nil || schema.Minimum == "" {
		return result, err
	}
	number, valid := new(big.Rat).SetString(fmt.Sprint(result))
	if !valid {
		return nil, errors.New("invalid numeric range value")
	}
	minimum, _ := new(big.Rat).SetString(schema.Minimum)
	maximum, _ := new(big.Rat).SetString(schema.Maximum)
	if number.Cmp(minimum) < 0 || number.Cmp(maximum) > 0 {
		return nil, errors.New("value is outside its declared range")
	}
	return result, nil
}
func decodeValue(value any, schema TypeSchema) (any, error) {
	switch schema.Type {
	case "enum":
		name, ok := value.(string)
		if !ok || !slices.Contains(schema.Values, name) {
			return nil, errors.New("unknown enum value")
		}
		return name, nil
	case "nullable":
		if value == nil {
			return nil, nil
		}
		return decodeTyped(value, *schema.Value)
	case "list":
		values, ok := value.([]any)
		if !ok {
			return nil, errors.New("expected list")
		}
		result := values
		for index, item := range values {
			decoded, err := decodeTyped(item, *schema.Value)
			if err != nil {
				return nil, err
			}
			result[index] = decoded
		}
		return result, nil
	case "record":
		object, ok := value.(map[string]any)
		if !ok {
			return nil, errors.New("expected record")
		}
		for name := range object {
			if _, ok := schema.Fields[name]; !ok {
				return nil, errors.New("unknown record fields")
			}
		}
		result := object
		for name, field := range schema.Fields {
			entry, exists := object[name]
			if !exists {
				return nil, errors.New("missing record fields")
			}
			decoded, err := decodeTyped(entry, field)
			if err != nil {
				return nil, err
			}
			result[name] = decoded
		}
		return result, nil
	case "int64", "duration", "model_id":
		switch number := value.(type) {
		case json.Number:
			if parsed, err := number.Int64(); err == nil {
				return parsed, nil
			}
		case int64:
			return number, nil
		case int:
			return int64(number), nil
		}
		return nil, errors.New("expected signed 64-bit integer")
	case "float64":
		switch number := value.(type) {
		case json.Number:
			parsed, err := number.Float64()
			if err == nil && !math.IsInf(parsed, 0) && !math.IsNaN(parsed) {
				return parsed, nil
			}
		case float64:
			if !math.IsInf(number, 0) && !math.IsNaN(number) {
				return number, nil
			}
		}
	case "bool":
		if boolean, ok := value.(bool); ok {
			return boolean, nil
		}
	case "json":
		return value, nil
	case "text", "id", "secret", "decimal", "uuid", "datetime", "date", "time":
		if text, ok := value.(string); ok {
			switch schema.Type {
			case "decimal":
				if !decimalPattern.MatchString(text) {
					return nil, errors.New("invalid decimal")
				}
			case "uuid":
				if !uuidPattern.MatchString(text) {
					return nil, errors.New("invalid UUID")
				}
			case "date":
				if _, err := time.Parse("2006-01-02", text); err != nil {
					return nil, err
				}
			case "time":
				if !timePattern.MatchString(text) {
					return nil, errors.New("invalid Time")
				}
				layout := "15:04:05"
				if len(text) == 12 {
					layout = "15:04:05.000"
				}
				if _, err := time.Parse(layout, text); err != nil {
					return nil, err
				}
			case "datetime":
				if !datetimePattern.MatchString(text) {
					return nil, errors.New("invalid DateTime")
				}
				parsed, err := time.Parse(time.RFC3339Nano, text)
				if err != nil || parsed.Nanosecond()%1_000_000 != 0 {
					return nil, errors.New("invalid DateTime")
				}
			}
			return text, nil
		}
	}
	return nil, errors.New("invalid typed Worker value")
}
