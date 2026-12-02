<?php

declare(strict_types=1);

namespace $PACKAGE$;

use Symfony\Component\Console\Attribute\AsCommand;
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;

/**
 * A TYPO3 console command.
 */
#[AsCommand(name: 'vendor:$NAME$', description: 'Describe the command.')]
final class $NAME$ extends Command
{
    /**
     * Runs the command.
     *
     * @param InputInterface $input The command input.
     * @param OutputInterface $output The command output.
     *
     * @return int The exit code.
     */
    protected function execute(InputInterface $input, OutputInterface $output): int
    {
        $END$

        return Command::SUCCESS;
    }
}
