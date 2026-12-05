import {
  HStack,
  IconButton,
  StackDivider,
  Text,
  useColorModeValue,
  NumberInput,
  NumberInputField,
  NumberInputStepper,
  NumberIncrementStepper,
  NumberDecrementStepper,
  Checkbox,
  Tooltip
} from '@chakra-ui/react'
import {
  HiArrowDownTray,
  HiArrowPath,
  HiArrowRight,
  HiArrowUp
} from 'react-icons/hi2'
import { useMacroContext } from '../../../contexts/macroContext'
import { MacroType, MacroTypeDefinitions } from '../../../constants/enums'
import { checkIfStringIsNonNumeric } from '../../../constants/utils'

export default function MacroTypeArea() {
  const { macro, updateMacroType, updateLoopCount } = useMacroContext()
  const borderColour = useColorModeValue('gray.400', 'gray.600')
  const typeIcons = [
    <HiArrowRight key="single" />,
    <HiArrowUp key="release" />,
    <HiArrowPath key="toggle" />,
    <HiArrowDownTray key="onhold" />
  ]

  const isLoopingMacro =
    macro.macro_type === 'Toggle' || macro.macro_type === 'OnHold'
  const isInfiniteLoop =
    macro.loop_count === null || macro.loop_count === undefined

  const handleInfiniteToggle = (checked: boolean) => {
    if (checked) {
      updateLoopCount(null)
    } else {
      updateLoopCount(10) // Default to 10 loops when unchecked
    }
  }

  const handleLoopCountChange = (
    valueAsString: string,
    valueAsNumber: number
  ) => {
    if (!isNaN(valueAsNumber) && valueAsNumber > 0) {
      updateLoopCount(valueAsNumber)
    }
  }

  return (
    <HStack
      w="fit"
      h="fit"
      p="2"
      border="1px"
      borderColor={borderColour}
      divider={<StackDivider />}
      rounded="md"
      spacing="12px"
    >
      <Text fontWeight="semibold" fontSize={['sm', 'md']}>
        Type
      </Text>
      <HStack>
        {(Object.keys(MacroType) as Array<keyof typeof MacroType>)
          .filter(checkIfStringIsNonNumeric)
          .map((value: string, index: number) => (
            <Tooltip label={MacroTypeDefinitions[index]} key={value}>
              <IconButton
                icon={typeIcons[index]}
                aria-label={value}
                size="sm"
                colorScheme={
                  macro.macro_type === value ? 'primary-accent' : 'gray'
                }
                onClick={() => updateMacroType(index)}
              ></IconButton>
            </Tooltip>
          ))}
      </HStack>

      {isLoopingMacro && (
        <HStack spacing="2">
          <Tooltip label="Repeat until stopped, or a set number of times">
            <Checkbox
              isChecked={isInfiniteLoop}
              onChange={(e) => handleInfiniteToggle(e.target.checked)}
              size="sm"
            >
              <Text fontSize={['xs', 'sm']} whiteSpace="nowrap">
                {'\u221E'}
              </Text>
            </Checkbox>
          </Tooltip>
          {!isInfiniteLoop && (
            <Tooltip label="Number of repeats">
              <NumberInput
                size="sm"
                min={1}
                max={10000}
                value={macro.loop_count ?? 10}
                onChange={handleLoopCountChange}
                w="80px"
              >
                <NumberInputField />
                <NumberInputStepper>
                  <NumberIncrementStepper />
                  <NumberDecrementStepper />
                </NumberInputStepper>
              </NumberInput>
            </Tooltip>
          )}
        </HStack>
      )}
    </HStack>
  )
}
